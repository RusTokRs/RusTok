use ipnet::IpNet;
use rustok_core::tenant_validation::TenantIdentifierValidator;
use rustok_events_module::IggyConfig;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use uuid::Uuid;

use rustok_storage::StorageConfig;

use rustok_cache::CacheDeploymentMode;

const MAX_OUTBOX_RELAY_BATCH_SIZE: u64 = 10_000;
const MAX_OUTBOX_RELAY_CONCURRENCY: usize = 128;
const MAX_OUTBOX_RELAY_INTERVAL_MS: u64 = 86_400_000;
const MAX_OUTBOX_RELAY_CLAIM_TTL_MS: u64 = 86_400_000;
const MAX_OUTBOX_RELAY_BACKOFF_MS: u64 = 86_400_000;
use rustok_events_module::MAX_EVENT_CHANNEL_CAPACITY;
const MAX_REMOTE_EXECUTOR_TIMING_MS: u64 = 86_400_000;

const DEFAULT_TENANT_ID: Uuid = Uuid::from_u128(1);

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RustokSettings {
    #[serde(default)]
    pub tenant: TenantSettings,
    #[serde(default)]
    pub build: BuildRuntimeSettings,
    #[serde(default)]
    pub search: SearchSettings,
    #[serde(default)]
    pub features: FeatureSettings,
    #[serde(default)]
    pub rate_limit: RateLimitSettings,
    #[serde(default)]
    pub events: EventSettings,
    #[serde(default)]
    pub email: EmailSettings,
    #[serde(default)]
    pub cache: CacheSettings,
    #[serde(default)]
    pub registry: RegistrySettings,
    #[serde(default)]
    pub runtime: RuntimeSettings,
    #[serde(default)]
    pub readiness: ReadinessSettings,
    #[serde(default)]
    pub storage: StorageConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RegistrySettings {
    #[serde(default)]
    pub remote_executor: RegistryRemoteExecutorSettings,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReadinessSettings {
    #[serde(default = "default_readiness_outbox_max_pending_lag_seconds")]
    pub outbox_max_pending_lag_seconds: u64,
    #[serde(default = "default_readiness_search_max_lag_seconds")]
    pub search_max_lag_seconds: u64,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RegistryRemoteExecutorSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub shared_token: Option<String>,
    #[serde(default = "default_registry_remote_executor_lease_ttl_ms")]
    pub lease_ttl_ms: u64,
    #[serde(default = "default_registry_remote_executor_requeue_scan_interval_ms")]
    pub requeue_scan_interval_ms: u64,
}

/// Cache configuration.
///
/// Auto retains the historical explicit URL/environment precedence. Memory
/// ignores Redis environment variables; Redis requires a selected target.
#[derive(Clone, Deserialize, Serialize, Default)]
pub struct CacheSettings {
    #[serde(default)]
    pub mode: CacheDeploymentMode,
    /// Explicit Redis URL, applicable to Auto and Redis modes.
    pub redis_url: Option<String>,
}

/// Email transport provider selector.
///
/// - `smtp` (default): sends via lettre directly using the `[email.smtp]` config
/// - `none`: email sending is disabled
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EmailProvider {
    #[default]
    Smtp,
    None,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct EmailSettings {
    #[serde(default)]
    pub enabled: bool,
    /// Deployment-wide cutover switch; enable only after recovery admission evidence.
    #[serde(default)]
    pub durable_auth_recovery_enabled: bool,
    #[serde(default)]
    pub provider: EmailProvider,
    #[serde(default)]
    pub allow_disabled_in_production: bool,
    #[serde(default)]
    pub smtp: SmtpSettings,
    #[serde(default = "default_email_from")]
    pub from: String,
    #[serde(default = "default_reset_base_url")]
    pub reset_base_url: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SmtpSettings {
    #[serde(default = "default_smtp_host")]
    pub host: String,
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// Additional trust anchor for a private relay, not a TLS bypass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_pem: Option<String>,
}

impl Default for SmtpSettings {
    fn default() -> Self {
        Self {
            host: default_smtp_host(),
            port: default_smtp_port(),
            username: String::new(),
            password: String::new(),
            ca_pem: None,
        }
    }
}

impl Default for EmailSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            durable_auth_recovery_enabled: false,
            provider: EmailProvider::Smtp,
            allow_disabled_in_production: false,
            smtp: SmtpSettings::default(),
            from: default_email_from(),
            reset_base_url: default_reset_base_url(),
        }
    }
}

pub(crate) fn valid_remote_executor_lease_ttl_ms(value: u64) -> bool {
    (1..=MAX_REMOTE_EXECUTOR_TIMING_MS).contains(&value)
}

pub(crate) fn normalize_registry_runner_token(value: &str) -> Option<&str> {
    let value = value.trim().trim_matches('"').trim();
    (!value.is_empty()).then_some(value)
}

impl RegistryRemoteExecutorSettings {
    pub(crate) fn configured_runner_token(&self) -> Option<&str> {
        self.shared_token
            .as_deref()
            .and_then(normalize_registry_runner_token)
    }

    pub(crate) fn validate_timing(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        if !valid_remote_executor_lease_ttl_ms(self.lease_ttl_ms) {
            return Err(format!(
                "rustok.registry.remote_executor.lease_ttl_ms must be between 1 and {MAX_REMOTE_EXECUTOR_TIMING_MS}"
            ));
        }
        if !(1..=MAX_REMOTE_EXECUTOR_TIMING_MS).contains(&self.requeue_scan_interval_ms) {
            return Err(format!(
                "rustok.registry.remote_executor.requeue_scan_interval_ms must be between 1 and {MAX_REMOTE_EXECUTOR_TIMING_MS}"
            ));
        }
        Ok(())
    }
}

impl Default for RegistryRemoteExecutorSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shared_token: None,
            lease_ttl_ms: default_registry_remote_executor_lease_ttl_ms(),
            requeue_scan_interval_ms: default_registry_remote_executor_requeue_scan_interval_ms(),
        }
    }
}

impl std::fmt::Debug for RegistryRemoteExecutorSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryRemoteExecutorSettings")
            .field("enabled", &self.enabled)
            .field(
                "shared_token_configured",
                &self.configured_runner_token().is_some(),
            )
            .field("lease_ttl_ms", &self.lease_ttl_ms)
            .field("requeue_scan_interval_ms", &self.requeue_scan_interval_ms)
            .finish()
    }
}

impl std::fmt::Debug for CacheSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheSettings")
            .field("mode", &self.mode)
            .field(
                "redis_url_configured",
                &self
                    .redis_url
                    .as_ref()
                    .is_some_and(|value| !value.trim().is_empty()),
            )
            .finish()
    }
}

impl std::fmt::Debug for EmailSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailSettings")
            .field("enabled", &self.enabled)
            .field(
                "durable_auth_recovery_enabled",
                &self.durable_auth_recovery_enabled,
            )
            .field("provider", &self.provider)
            .field(
                "allow_disabled_in_production",
                &self.allow_disabled_in_production,
            )
            .field("smtp", &self.smtp)
            .field("from_configured", &!self.from.trim().is_empty())
            .field(
                "reset_base_url_configured",
                &!self.reset_base_url.trim().is_empty(),
            )
            .finish()
    }
}

impl std::fmt::Debug for SmtpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username_configured", &!self.username.is_empty())
            .field("password_configured", &!self.password.is_empty())
            .finish()
    }
}

impl std::fmt::Debug for SearchSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchSettings")
            .field("enabled", &self.enabled)
            .field("driver", &self.driver)
            .field("url_configured", &!self.url.trim().is_empty())
            .field(
                "api_key_configured",
                &self
                    .api_key
                    .as_ref()
                    .is_some_and(|value| !value.trim().is_empty()),
            )
            .field("index_prefix", &self.index_prefix)
            .field("reindex", &self.reindex)
            .field(
                "product_catalog_pilot_configured",
                &self.product_catalog_pilot.is_some(),
            )
            .finish()
    }
}

impl Default for ReadinessSettings {
    fn default() -> Self {
        Self {
            outbox_max_pending_lag_seconds: default_readiness_outbox_max_pending_lag_seconds(),
            search_max_lag_seconds: default_readiness_search_max_lag_seconds(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EventSettings {
    /// Default-off admission for SalesChannel Index refresh publication, not Storefront serving.
    #[serde(default)]
    pub sales_channel_index_refresh_enabled: bool,
    #[serde(default)]
    pub delivery_profile: EventDeliveryProfile,
    #[serde(default = "default_relay_interval_ms")]
    pub relay_interval_ms: u64,
    #[serde(default = "default_relay_batch_size")]
    pub relay_batch_size: u64,
    #[serde(default = "default_relay_max_concurrency")]
    pub relay_max_concurrency: usize,
    #[serde(default = "default_relay_claim_ttl_ms")]
    pub relay_claim_ttl_ms: u64,
    #[serde(default = "default_event_channel_capacity")]
    pub channel_capacity: usize,
    #[serde(default)]
    pub relay_retry_policy: RelayRetryPolicy,
    #[serde(default)]
    pub dlq: DlqSettings,
    #[serde(default)]
    pub outbox_retention: OutboxRetentionSettings,
    #[serde(default)]
    pub backpressure: EventBackpressureSettings,
    #[serde(default)]
    pub iggy: IggyConfig,
    #[serde(default)]
    pub iggy_journal: Option<IggyJournalSettings>,
}

pub use rustok_events_module::IggyJournalSettings;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EventBackpressureSettings {
    /// Enables configurable warning/critical thresholds. The server-owned
    /// EventBus-to-Outbox bridge always enforces a hard admission bound at
    /// broadcast capacity, even when this option is false, so the durable
    /// forwarder cannot silently lag.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_backpressure_max_queue_depth")]
    pub max_queue_depth: usize,
    #[serde(default = "default_backpressure_warning_threshold")]
    pub warning_threshold: f64,
    #[serde(default = "default_backpressure_critical_threshold")]
    pub critical_threshold: f64,
}

impl Default for EventBackpressureSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_queue_depth: default_backpressure_max_queue_depth(),
            warning_threshold: default_backpressure_warning_threshold(),
            critical_threshold: default_backpressure_critical_threshold(),
        }
    }
}

pub use rustok_events_module::{DlqSettings, OutboxRetentionSettings, RelayRetryPolicy};

pub use rustok_events_module::EventDeliveryProfile;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TenantResolutionMode {
    #[default]
    Header,
    #[serde(alias = "domain")]
    Host,
    Subdomain,
}

impl TenantResolutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Host => "host",
            Self::Subdomain => "subdomain",
        }
    }
}

impl std::fmt::Display for TenantResolutionMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TenantRuntimeProfile {
    #[default]
    MultiTenant,
    SingleTenant,
    Development,
}

impl TenantRuntimeProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MultiTenant => "multi_tenant",
            Self::SingleTenant => "single_tenant",
            Self::Development => "development",
        }
    }

    pub const fn derives_tenant_from_request(self) -> bool {
        !matches!(self, Self::SingleTenant)
    }
}

impl std::fmt::Display for TenantRuntimeProfile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TenantSettings {
    #[serde(default)]
    pub profile: TenantRuntimeProfile,
    /// Optional assertion for previously deployed configurations.
    /// The profile alone selects the runtime behavior.
    #[serde(
        default,
        deserialize_with = "deserialize_tenant_enabled_assertion",
        skip_serializing_if = "Option::is_none"
    )]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub resolution: TenantResolutionMode,
    #[serde(default = "default_header_name")]
    pub header_name: String,
    #[serde(default = "default_tenant_id")]
    pub default_id: Uuid,
    #[serde(default)]
    pub fallback_mode: TenantFallbackMode,
    #[serde(default)]
    pub base_domains: Vec<String>,
}

fn deserialize_tenant_enabled_assertion<'de, D>(value: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    bool::deserialize(value).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FeatureSettings {
    #[serde(default = "default_true")]
    pub registration_enabled: bool,
    #[serde(default)]
    pub email_verification: bool,
    #[serde(default = "default_true")]
    pub multi_tenant: bool,
    #[serde(default = "default_true")]
    pub search_indexing: bool,
    #[serde(default)]
    pub oauth_enabled: bool,
    /// Master switch for invitation issuance and acceptance.
    #[serde(default = "default_true")]
    pub invites_enabled: bool,
    /// When true, public registration is closed and accounts can only
    /// be created by accepting an administrator-issued invitation.
    #[serde(default)]
    pub invite_only_registration: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SearchSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_search_driver")]
    pub driver: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_index_prefix")]
    pub index_prefix: String,
    #[serde(default)]
    pub reindex: SearchReindexSettings,
    /// Optional single-scope exact Product Search pilot. Absent by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_catalog_pilot: Option<ProductCatalogPilotSettings>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProductCatalogPilotSettings {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub channel_slug: String,
    pub locale: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SearchReindexSettings {
    #[serde(default = "default_search_reindex_parallelism")]
    pub parallelism: usize,
    #[serde(default = "default_search_reindex_entity_budget")]
    pub entity_budget: usize,
    #[serde(default = "default_search_reindex_yield_every")]
    pub yield_every: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct BuildRuntimeSettings {
    /// Enables the trusted static deployment adapter used by installer flows.
    /// It does not start a server-local build worker.
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RateLimitSettings {
    // Fail closed: rate limiting is enabled by default and may be disabled
    // only in development. Settings validation rejects `enabled = false` in
    // production security mode. Login/registration endpoints are internet-facing
    // credential surfaces and must never ship unthrottled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub backend: RateLimitBackendKind,
    #[serde(default = "default_rate_limit_redis_key_prefix")]
    pub redis_key_prefix: String,
    #[serde(default = "default_requests_per_minute")]
    pub requests_per_minute: u32,
    #[serde(default = "default_burst")]
    pub burst: u32,
    #[serde(default = "default_auth_requests_per_minute")]
    pub auth_requests_per_minute: u32,
    #[serde(default = "default_auth_burst")]
    pub auth_burst: u32,
    #[serde(default = "default_oauth_requests_per_minute")]
    pub oauth_requests_per_minute: u32,
    #[serde(default = "default_oauth_burst")]
    pub oauth_burst: u32,
    /// Charge an additional verified bearer-derived scope after the mandatory
    /// IP budget (except in the IP-only Auth namespace).
    #[serde(default = "default_trusted_auth_dimensions")]
    pub trusted_auth_dimensions: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeSettings {
    #[serde(default)]
    pub host_mode: RuntimeHostMode,
    #[serde(default)]
    pub background_workers: RuntimeBackgroundWorkerSettings,
    #[serde(default)]
    pub guardrails: RuntimeGuardrailSettings,
    #[serde(default)]
    pub request_trust: RequestTrustSettings,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeBackgroundWorkerSettings {
    #[serde(default = "default_true")]
    pub workflow_cron_enabled: bool,
    #[serde(default = "default_true")]
    pub seo_bulk_enabled: bool,
    #[serde(default = "default_true")]
    pub seo_sitemap_enabled: bool,
    #[serde(default = "default_true")]
    pub seo_index_repair_enabled: bool,
    #[serde(default = "default_true")]
    pub auth_retention_enabled: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TenantFallbackMode {
    #[default]
    Disabled,
    DefaultTenant,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum TenantSettingsError {
    ProfileEnabledMismatch {
        profile: TenantRuntimeProfile,
        enabled: bool,
    },
    InvalidHeaderName(String),
    ChannelSelectorHeaderReserved(String),
    InvalidDefaultTenantId,
    MissingSubdomainBaseDomain,
    FallbackRequiresDevelopmentProfile,
    FallbackRequiresHeaderMode,
    DevelopmentProfileForbiddenInProduction,
}

impl std::fmt::Display for TenantSettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ProfileEnabledMismatch { profile, enabled } => write!(
                formatter,
                "rustok.tenant.profile={profile} is inconsistent with rustok.tenant.enabled={enabled}; single_tenant requires enabled=false and request-derived profiles require enabled=true"
            ),
            Self::InvalidHeaderName(value) => {
                write!(formatter, "rustok.tenant.header_name `{value}` is not a valid HTTP header name")
            }
            Self::ChannelSelectorHeaderReserved(value) => write!(
                formatter,
                "rustok.tenant.header_name `{value}` is reserved for Channel selection, not Tenant routing"
            ),
            Self::InvalidDefaultTenantId => formatter.write_str(
                "rustok.tenant.default_id must not be nil when used for tenant resolution",
            ),
            Self::MissingSubdomainBaseDomain => formatter.write_str(
                "rustok.tenant.base_domains must contain at least one domain when resolution=subdomain",
            ),
            Self::FallbackRequiresDevelopmentProfile => formatter.write_str(
                "rustok.tenant.fallback_mode=default_tenant requires rustok.tenant.profile=development",
            ),
            Self::FallbackRequiresHeaderMode => formatter.write_str(
                "rustok.tenant.fallback_mode=default_tenant is only valid with resolution=header",
            ),
            Self::DevelopmentProfileForbiddenInProduction => formatter.write_str(
                "rustok.tenant.profile=development is forbidden in production; use multi_tenant or single_tenant",
            ),
        }
    }
}

impl std::error::Error for TenantSettingsError {}

impl TenantSettings {
    pub fn validate(&self) -> Result<(), TenantSettingsError> {
        if let Some(enabled) = self.enabled
            && enabled != self.profile.derives_tenant_from_request()
        {
            return Err(TenantSettingsError::ProfileEnabledMismatch {
                profile: self.profile,
                enabled,
            });
        }

        if self.fallback_mode == TenantFallbackMode::DefaultTenant
            && self.profile != TenantRuntimeProfile::Development
        {
            return Err(TenantSettingsError::FallbackRequiresDevelopmentProfile);
        }

        if (self.profile == TenantRuntimeProfile::SingleTenant
            || self.fallback_mode == TenantFallbackMode::DefaultTenant)
            && self.default_id.is_nil()
        {
            return Err(TenantSettingsError::InvalidDefaultTenantId);
        }

        if self.profile == TenantRuntimeProfile::SingleTenant {
            return Ok(());
        }

        let header = axum::http::HeaderName::from_bytes(self.header_name.as_bytes())
            .map_err(|_| TenantSettingsError::InvalidHeaderName(self.header_name.clone()))?;
        if self.resolution == TenantResolutionMode::Header
            && matches!(header.as_str(), "x-channel-id" | "x-channel-slug")
        {
            return Err(TenantSettingsError::ChannelSelectorHeaderReserved(
                self.header_name.clone(),
            ));
        }

        if self.resolution == TenantResolutionMode::Subdomain && self.base_domains.is_empty() {
            return Err(TenantSettingsError::MissingSubdomainBaseDomain);
        }

        if self.fallback_mode == TenantFallbackMode::DefaultTenant
            && self.resolution != TenantResolutionMode::Header
        {
            return Err(TenantSettingsError::FallbackRequiresHeaderMode);
        }

        Ok(())
    }

    pub fn validate_for_environment(&self, production: bool) -> Result<(), TenantSettingsError> {
        self.validate()?;
        if production && self.profile == TenantRuntimeProfile::Development {
            return Err(TenantSettingsError::DevelopmentProfileForbiddenInProduction);
        }
        Ok(())
    }
}

pub use rustok_build::BuildRuntimeMode as RuntimeHostMode;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RequestTrustSettings {
    #[serde(default)]
    pub forwarded_headers_mode: ForwardedHeadersMode,
    #[serde(default)]
    pub trusted_proxy_cidrs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ForwardedHeadersMode {
    #[default]
    Ignore,
    TrustedOnly,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeGuardrailSettings {
    #[serde(default)]
    pub rollout: GuardrailRolloutMode,
    #[serde(default)]
    pub rate_limit_memory_thresholds: RateLimitMemoryGuardrailSettings,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RateLimitMemoryGuardrailSettings {
    #[serde(default = "default_runtime_guardrail_api_warning_entries")]
    pub api_warning_entries: usize,
    #[serde(default = "default_runtime_guardrail_api_critical_entries")]
    pub api_critical_entries: usize,
    #[serde(default = "default_runtime_guardrail_auth_warning_entries")]
    pub auth_warning_entries: usize,
    #[serde(default = "default_runtime_guardrail_auth_critical_entries")]
    pub auth_critical_entries: usize,
    #[serde(default = "default_runtime_guardrail_oauth_warning_entries")]
    pub oauth_warning_entries: usize,
    #[serde(default = "default_runtime_guardrail_oauth_critical_entries")]
    pub oauth_critical_entries: usize,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RateLimitBackendKind {
    #[default]
    Memory,
    Redis,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailRolloutMode {
    Observe,
    #[default]
    Enforce,
}

impl Default for TenantSettings {
    fn default() -> Self {
        Self {
            profile: TenantRuntimeProfile::MultiTenant,
            enabled: None,
            resolution: TenantResolutionMode::Header,
            header_name: default_header_name(),
            default_id: default_tenant_id(),
            fallback_mode: TenantFallbackMode::Disabled,
            base_domains: Vec::new(),
        }
    }
}

impl Default for FeatureSettings {
    fn default() -> Self {
        Self {
            registration_enabled: true,
            email_verification: false,
            multi_tenant: true,
            search_indexing: true,
            oauth_enabled: false,
            invites_enabled: true,
            invite_only_registration: false,
        }
    }
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            driver: default_search_driver(),
            url: String::new(),
            api_key: None,
            index_prefix: default_index_prefix(),
            reindex: SearchReindexSettings::default(),
            product_catalog_pilot: None,
        }
    }
}

impl Default for EventSettings {
    fn default() -> Self {
        Self {
            sales_channel_index_refresh_enabled: false,
            delivery_profile: EventDeliveryProfile::default(),
            relay_interval_ms: default_relay_interval_ms(),
            relay_batch_size: default_relay_batch_size(),
            relay_max_concurrency: default_relay_max_concurrency(),
            relay_claim_ttl_ms: default_relay_claim_ttl_ms(),
            channel_capacity: default_event_channel_capacity(),
            relay_retry_policy: RelayRetryPolicy::default(),
            dlq: DlqSettings::default(),
            outbox_retention: OutboxRetentionSettings::default(),
            backpressure: EventBackpressureSettings::default(),
            iggy: IggyConfig::default(),
            iggy_journal: None,
        }
    }
}

impl Default for SearchReindexSettings {
    fn default() -> Self {
        Self {
            parallelism: default_search_reindex_parallelism(),
            entity_budget: default_search_reindex_entity_budget(),
            yield_every: default_search_reindex_yield_every(),
        }
    }
}

impl Default for RateLimitSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: RateLimitBackendKind::Memory,
            redis_key_prefix: default_rate_limit_redis_key_prefix(),
            requests_per_minute: default_requests_per_minute(),
            burst: default_burst(),
            auth_requests_per_minute: default_auth_requests_per_minute(),
            auth_burst: default_auth_burst(),
            oauth_requests_per_minute: default_oauth_requests_per_minute(),
            oauth_burst: default_oauth_burst(),
            trusted_auth_dimensions: default_trusted_auth_dimensions(),
        }
    }
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            host_mode: RuntimeHostMode::Full,
            background_workers: RuntimeBackgroundWorkerSettings::default(),
            guardrails: RuntimeGuardrailSettings::default(),
            request_trust: RequestTrustSettings::default(),
        }
    }
}

impl Default for RuntimeBackgroundWorkerSettings {
    fn default() -> Self {
        Self {
            workflow_cron_enabled: true,
            seo_bulk_enabled: true,
            seo_sitemap_enabled: true,
            seo_index_repair_enabled: true,
            auth_retention_enabled: true,
        }
    }
}

impl Default for RequestTrustSettings {
    fn default() -> Self {
        Self {
            forwarded_headers_mode: ForwardedHeadersMode::Ignore,
            trusted_proxy_cidrs: Vec::new(),
        }
    }
}

impl Default for RuntimeGuardrailSettings {
    fn default() -> Self {
        Self {
            rollout: GuardrailRolloutMode::Enforce,
            rate_limit_memory_thresholds: RateLimitMemoryGuardrailSettings::default(),
        }
    }
}

impl Default for RateLimitMemoryGuardrailSettings {
    fn default() -> Self {
        Self {
            api_warning_entries: default_runtime_guardrail_api_warning_entries(),
            api_critical_entries: default_runtime_guardrail_api_critical_entries(),
            auth_warning_entries: default_runtime_guardrail_auth_warning_entries(),
            auth_critical_entries: default_runtime_guardrail_auth_critical_entries(),
            oauth_warning_entries: default_runtime_guardrail_oauth_warning_entries(),
            oauth_critical_entries: default_runtime_guardrail_oauth_critical_entries(),
        }
    }
}

impl RustokSettings {
    pub fn from_settings(settings: &Option<serde_json::Value>) -> Result<Self, serde_json::Error> {
        let root = settings.clone().unwrap_or_else(|| serde_json::json!({}));
        let rustok = root
            .get("rustok")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let mut parsed: Self = serde_json::from_value(rustok)?;
        parsed
            .registry
            .remote_executor
            .validate_timing()
            .map_err(settings_validation_error)?;
        apply_email_environment_overrides(&mut parsed.email)?;
        parsed.email.from = parsed.email.from.trim().to_string();
        parsed.email.reset_base_url = parsed.email.reset_base_url.trim().to_string();
        parsed.email.smtp.host = parsed.email.smtp.host.trim().to_string();
        parsed.email.smtp.username = parsed.email.smtp.username.trim().to_string();

        if let Some(raw_profile) = read_optional_environment_value("RUSTOK_EVENT_DELIVERY_PROFILE")?
        {
            parsed.events.delivery_profile = parse_event_delivery_profile(&raw_profile)?;
        }

        if let Some(raw_host_mode) = read_optional_environment_value("RUSTOK_RUNTIME_HOST_MODE")? {
            parsed.runtime.host_mode = parse_runtime_host_mode(&raw_host_mode)?;
        }

        parsed.tenant.header_name = parsed.tenant.header_name.trim().to_string();
        if parsed.tenant.header_name.is_empty() {
            parsed.tenant.header_name = default_header_name();
        }

        parsed.tenant.base_domains = parsed
            .tenant
            .base_domains
            .iter()
            .map(|domain| {
                TenantIdentifierValidator::validate_host(domain).map_err(|error| {
                    settings_validation_error(format!(
                        "invalid rustok.tenant.base_domains entry `{domain}`: {error}"
                    ))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        parsed
            .tenant
            .base_domains
            .sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        parsed.tenant.base_domains.dedup();

        parsed
            .tenant
            .validate_for_environment(is_production_security_mode())
            .map_err(|error| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    error.to_string(),
                ))
            })?;

        for cidr in &parsed.runtime.request_trust.trusted_proxy_cidrs {
            IpNet::from_str(cidr.trim()).map_err(|error| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "invalid rustok.runtime.request_trust.trusted_proxy_cidrs entry `{cidr}`: {error}"
                    ),
                ))
            })?;
        }

        if parsed.events.relay_retry_policy.max_attempts <= 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.events.relay_retry_policy.max_attempts must be > 0",
            )));
        }

        let relay_backoff = &parsed.events.relay_retry_policy;
        if relay_backoff.base_backoff_ms == 0
            || relay_backoff.max_backoff_ms < relay_backoff.base_backoff_ms
            || relay_backoff.max_backoff_ms > MAX_OUTBOX_RELAY_BACKOFF_MS
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.relay_retry_policy requires positive base_backoff_ms, max_backoff_ms >= base_backoff_ms, and max_backoff_ms <= {MAX_OUTBOX_RELAY_BACKOFF_MS}"
                ),
            )));
        }

        if parsed.events.dlq.max_attempts <= 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.events.dlq.max_attempts must be > 0",
            )));
        }

        if parsed.events.channel_capacity == 0
            || parsed.events.channel_capacity > MAX_EVENT_CHANNEL_CAPACITY
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.channel_capacity must be between 1 and {MAX_EVENT_CHANNEL_CAPACITY}"
                ),
            )));
        }

        if parsed.events.relay_interval_ms == 0
            || parsed.events.relay_interval_ms > MAX_OUTBOX_RELAY_INTERVAL_MS
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.relay_interval_ms must be between 1 and {MAX_OUTBOX_RELAY_INTERVAL_MS}"
                ),
            )));
        }

        if std::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(
                parsed.events.relay_interval_ms,
            ))
            .is_none()
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.events.relay_interval_ms exceeds the supported monotonic-clock range",
            )));
        }

        if parsed.events.relay_batch_size == 0
            || parsed.events.relay_batch_size > MAX_OUTBOX_RELAY_BATCH_SIZE
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.relay_batch_size must be between 1 and {MAX_OUTBOX_RELAY_BATCH_SIZE}"
                ),
            )));
        }

        if parsed.events.relay_max_concurrency == 0
            || parsed.events.relay_max_concurrency > MAX_OUTBOX_RELAY_CONCURRENCY
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.relay_max_concurrency must be between 1 and {MAX_OUTBOX_RELAY_CONCURRENCY}"
                ),
            )));
        }

        if parsed.events.relay_claim_ttl_ms == 0
            || parsed.events.relay_claim_ttl_ms > MAX_OUTBOX_RELAY_CLAIM_TTL_MS
        {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "rustok.events.relay_claim_ttl_ms must be between 1 and {MAX_OUTBOX_RELAY_CLAIM_TTL_MS}"
                ),
            )));
        }

        if parsed.readiness.outbox_max_pending_lag_seconds == 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.readiness.outbox_max_pending_lag_seconds must be > 0",
            )));
        }

        if parsed.readiness.search_max_lag_seconds == 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.readiness.search_max_lag_seconds must be > 0",
            )));
        }

        let production_environment = is_production_environment();
        if is_production_security_mode() && !parsed.rate_limit.enabled {
            return Err(settings_validation_error(
                "rustok.rate_limit.enabled=false is forbidden in production security mode; Auth, OAuth and API rate limits must remain enabled",
            ));
        }

        if production_environment
            && email_delivery_is_disabled(&parsed.email)
            && !parsed.email.allow_disabled_in_production
            && !email_disabled_production_override_enabled()
        {
            return Err(settings_validation_error(
                "rustok.email is disabled in production; configure an email provider or set rustok.email.allow_disabled_in_production=true / RUSTOK_EMAIL_ALLOW_DISABLED_IN_PRODUCTION=true as an explicit emergency override",
            ));
        }
        validate_email_settings(&parsed.email, production_environment)?;
        if parsed.features.email_verification && email_delivery_is_disabled(&parsed.email) {
            return Err(settings_validation_error(
                "rustok.features.email_verification=true requires rustok.email.enabled=true and rustok.email.provider=smtp",
            ));
        }

        let backpressure = &parsed.events.backpressure;
        if backpressure.enabled {
            if backpressure.max_queue_depth == 0 {
                return Err(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "rustok.events.backpressure.max_queue_depth must be > 0",
                )));
            }

            if backpressure.warning_threshold <= 0.0
                || !(0.0..1.0).contains(&backpressure.warning_threshold)
            {
                return Err(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "rustok.events.backpressure.warning_threshold must be in range (0, 1)",
                )));
            }

            if !(backpressure.warning_threshold..=1.0).contains(&backpressure.critical_threshold)
                || backpressure.critical_threshold <= backpressure.warning_threshold
            {
                return Err(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "rustok.events.backpressure.critical_threshold must be in range (warning_threshold, 1]",
                )));
            }
        }

        if parsed.search.reindex.parallelism == 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.search.reindex.parallelism must be > 0",
            )));
        }

        if parsed.search.reindex.entity_budget == 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.search.reindex.entity_budget must be > 0",
            )));
        }

        if parsed.search.reindex.yield_every == 0 {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rustok.search.reindex.yield_every must be > 0",
            )));
        }

        if parsed.cache.mode == CacheDeploymentMode::Memory
            && parsed
                .cache
                .redis_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
        {
            return Err(settings_validation_error(
                "rustok.cache.mode=memory contradicts an explicit rustok.cache.redis_url",
            ));
        }

        let cache_redis_url = parsed
            .cache
            .mode
            .resolve_url(parsed.cache.redis_url.as_deref());
        if parsed.cache.mode == CacheDeploymentMode::Redis && cache_redis_url.is_none() {
            return Err(settings_validation_error(
                "rustok.cache.mode=redis requires rustok.cache.redis_url, RUSTOK_REDIS_URL or REDIS_URL",
            ));
        }

        if parsed.rate_limit.enabled && parsed.rate_limit.backend == RateLimitBackendKind::Redis {
            if parsed.cache.mode == CacheDeploymentMode::Memory {
                return Err(settings_validation_error(
                    "rustok.rate_limit.backend=redis contradicts rustok.cache.mode=memory",
                ));
            }
            if cache_redis_url.is_none() {
                return Err(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "rustok.rate_limit.backend=redis requires rustok.cache.redis_url, RUSTOK_REDIS_URL or REDIS_URL",
                )));
            }

            if parsed.rate_limit.redis_key_prefix.trim().is_empty() {
                return Err(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "rustok.rate_limit.redis_key_prefix must not be empty when backend=redis",
                )));
            }
        }

        validate_guardrail_threshold(
            "rustok.runtime.guardrails.rate_limit_memory_thresholds.api",
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .api_warning_entries,
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .api_critical_entries,
        )?;
        validate_guardrail_threshold(
            "rustok.runtime.guardrails.rate_limit_memory_thresholds.auth",
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .auth_warning_entries,
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .auth_critical_entries,
        )?;
        validate_guardrail_threshold(
            "rustok.runtime.guardrails.rate_limit_memory_thresholds.oauth",
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .oauth_warning_entries,
            parsed
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .oauth_critical_entries,
        )?;

        Ok(parsed)
    }
}

impl RuntimeSettings {
    pub fn is_registry_only(&self) -> bool {
        self.host_mode == RuntimeHostMode::RegistryOnly
    }

    pub fn is_worker_only(&self) -> bool {
        self.host_mode == RuntimeHostMode::Worker
    }

    pub fn is_api_only(&self) -> bool {
        self.host_mode == RuntimeHostMode::Api
    }

    pub fn is_admin_ssr(&self) -> bool {
        self.host_mode == RuntimeHostMode::AdminSsr
    }

    pub fn is_storefront_ssr(&self) -> bool {
        self.host_mode == RuntimeHostMode::StorefrontSsr
    }

    /// Whether this host publishes the request-serving application surfaces.
    ///
    /// Worker and registry-only processes intentionally do not compose HTTP
    /// application routes or GraphQL-owned cache services.
    pub fn serves_http(&self) -> bool {
        matches!(
            self.host_mode,
            RuntimeHostMode::Full
                | RuntimeHostMode::Api
                | RuntimeHostMode::AdminSsr
                | RuntimeHostMode::StorefrontSsr
        )
    }

    pub fn runs_background_workers(&self) -> bool {
        matches!(
            self.host_mode,
            RuntimeHostMode::Full | RuntimeHostMode::Worker
        )
    }
}

/// Cached, shared reference to the parsed [`RustokSettings`].
///
/// Stored in the server runtime at bootstrap time so that per-request
/// middleware (tenant resolution, channel resolution, etc.) can read
/// configuration without re-parsing `ctx.config.settings` (JSON
/// deserialisation + env-var overrides) on every HTTP request.
#[derive(Clone)]
pub struct SharedRustokSettings(pub std::sync::Arc<RustokSettings>);

fn parse_event_delivery_profile(value: &str) -> Result<EventDeliveryProfile, serde_json::Error> {
    EventDeliveryProfile::parse(value).ok_or_else(|| {
        serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "Invalid RUSTOK_EVENT_DELIVERY_PROFILE='{value}'. Expected one of: outbox or iggy"
            ),
        ))
    })
}

fn parse_runtime_host_mode(value: &str) -> Result<RuntimeHostMode, serde_json::Error> {
    match value.trim().to_ascii_lowercase().as_str() {
        "full" => Ok(RuntimeHostMode::Full),
        "registry_only" => Ok(RuntimeHostMode::RegistryOnly),
        "api" => Ok(RuntimeHostMode::Api),
        "admin_ssr" => Ok(RuntimeHostMode::AdminSsr),
        "storefront_ssr" => Ok(RuntimeHostMode::StorefrontSsr),
        "worker" => Ok(RuntimeHostMode::Worker),
        other => Err(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "invalid RUSTOK_RUNTIME_HOST_MODE `{other}`; expected `full`, `registry_only`, `api`, `admin_ssr`, `storefront_ssr`, or `worker`"
            ),
        ))),
    }
}

fn default_tenant_id() -> Uuid {
    DEFAULT_TENANT_ID
}

fn default_header_name() -> String {
    "X-Tenant-ID".to_string()
}

fn default_true() -> bool {
    true
}

fn default_search_driver() -> String {
    "meilisearch".to_string()
}

fn default_index_prefix() -> String {
    "rustok_".to_string()
}

fn default_search_reindex_parallelism() -> usize {
    4
}

fn default_search_reindex_entity_budget() -> usize {
    500
}

fn default_search_reindex_yield_every() -> u64 {
    50
}

fn default_registry_remote_executor_lease_ttl_ms() -> u64 {
    120_000
}

fn default_registry_remote_executor_requeue_scan_interval_ms() -> u64 {
    15_000
}

fn default_requests_per_minute() -> u32 {
    60
}

fn default_rate_limit_redis_key_prefix() -> String {
    "rate-limit:v1".to_string()
}

fn default_burst() -> u32 {
    10
}

fn default_auth_requests_per_minute() -> u32 {
    20
}

fn default_auth_burst() -> u32 {
    0
}

fn default_oauth_requests_per_minute() -> u32 {
    30
}

fn default_oauth_burst() -> u32 {
    5
}

fn default_trusted_auth_dimensions() -> bool {
    true
}

fn default_relay_interval_ms() -> u64 {
    1_000
}

fn default_relay_batch_size() -> u64 {
    100
}

fn default_relay_max_concurrency() -> usize {
    8
}

fn default_relay_claim_ttl_ms() -> u64 {
    60_000
}

fn default_readiness_outbox_max_pending_lag_seconds() -> u64 {
    300
}

fn default_readiness_search_max_lag_seconds() -> u64 {
    300
}

fn default_event_channel_capacity() -> usize {
    128
}

fn default_backpressure_max_queue_depth() -> usize {
    10_000
}

fn default_backpressure_warning_threshold() -> f64 {
    0.7
}

fn default_backpressure_critical_threshold() -> f64 {
    0.9
}

fn default_email_from() -> String {
    "no-reply@rustok.local".to_string()
}

fn default_runtime_guardrail_api_warning_entries() -> usize {
    5_000
}

fn default_runtime_guardrail_api_critical_entries() -> usize {
    20_000
}

fn default_runtime_guardrail_auth_warning_entries() -> usize {
    1_000
}

fn default_runtime_guardrail_auth_critical_entries() -> usize {
    5_000
}

fn default_runtime_guardrail_oauth_warning_entries() -> usize {
    1_000
}

fn default_runtime_guardrail_oauth_critical_entries() -> usize {
    5_000
}

fn default_reset_base_url() -> String {
    "http://localhost:3000/reset-password".to_string()
}

fn validate_guardrail_threshold(
    namespace: &str,
    warning_entries: usize,
    critical_entries: usize,
) -> Result<(), serde_json::Error> {
    if warning_entries == 0 {
        return Err(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{namespace}.warning_entries must be > 0"),
        )));
    }

    if critical_entries <= warning_entries {
        return Err(serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{namespace}.critical_entries must be > warning_entries"),
        )));
    }

    Ok(())
}

fn default_smtp_host() -> String {
    "localhost".to_string()
}

fn default_smtp_port() -> u16 {
    1025
}

fn settings_validation_error(message: impl Into<String>) -> serde_json::Error {
    serde_json::Error::io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message.into(),
    ))
}

fn optional_environment_value_from(
    name: &str,
    value: std::result::Result<String, std::env::VarError>,
) -> Result<Option<String>, serde_json::Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(settings_validation_error(format!(
            "{name} must be valid UTF-8"
        ))),
    }
}

pub(crate) fn read_optional_environment_value(
    name: &str,
) -> Result<Option<String>, serde_json::Error> {
    optional_environment_value_from(name, std::env::var(name))
}

fn parse_email_environment_bool(name: &str, value: &str) -> Result<bool, serde_json::Error> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(settings_validation_error(format!(
            "{name} must be one of true/false, 1/0, yes/no, or on/off"
        ))),
    }
}

fn apply_email_environment_overrides(email: &mut EmailSettings) -> Result<(), serde_json::Error> {
    const DURABLE_RECOVERY_ENV: &str = "RUSTOK_EMAIL_DURABLE_AUTH_RECOVERY_ENABLED";
    if let Some(value) = read_optional_environment_value(DURABLE_RECOVERY_ENV)? {
        email.durable_auth_recovery_enabled =
            parse_email_environment_bool(DURABLE_RECOVERY_ENV, &value)?;
    }
    if let Some(value) = read_optional_environment_value("EMAIL_ENABLED")? {
        email.enabled = parse_email_environment_bool("EMAIL_ENABLED", &value)?;
    }
    if let Some(value) = read_optional_environment_value("EMAIL_PROVIDER")? {
        email.provider = match value.trim().to_ascii_lowercase().as_str() {
            "smtp" => EmailProvider::Smtp,
            "none" => EmailProvider::None,
            _ => {
                return Err(settings_validation_error(
                    "EMAIL_PROVIDER must be either smtp or none",
                ));
            }
        };
    }
    if let Some(value) = read_optional_environment_value("EMAIL_FROM")? {
        email.from = value.trim().to_string();
    }
    if let Some(value) = read_optional_environment_value("RESET_BASE_URL")? {
        email.reset_base_url = value.trim().to_string();
    }
    if let Some(value) = read_optional_environment_value("SMTP_HOST")? {
        email.smtp.host = value.trim().to_string();
    }
    if let Some(value) = read_optional_environment_value("SMTP_PORT")? {
        let port = value.trim().parse::<u16>().map_err(|_| {
            settings_validation_error("SMTP_PORT must be an integer from 1 through 65535")
        })?;
        if port == 0 {
            return Err(settings_validation_error(
                "SMTP_PORT must be greater than zero",
            ));
        }
        email.smtp.port = port;
    }
    if let Some(value) = read_optional_environment_value("SMTP_USERNAME")? {
        email.smtp.username = value.trim().to_string();
    }
    if let Some(value) = read_optional_environment_value("SMTP_PASSWORD")? {
        email.smtp.password = value;
    }
    Ok(())
}

fn is_placeholder_email_value(value: &str) -> bool {
    const PLACEHOLDERS: &[&str] = &[
        "change_me",
        "change-me",
        "changeme",
        "replace_me",
        "replace-me",
        "placeholder",
    ];
    let normalized = value.trim().to_ascii_lowercase();
    PLACEHOLDERS
        .iter()
        .any(|placeholder| normalized.contains(placeholder))
}

fn is_local_or_placeholder_email_host(host: &str) -> bool {
    let normalized = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    normalized.is_empty()
        || normalized == "localhost"
        || normalized == "localhost.localdomain"
        || normalized.ends_with(".localhost")
        || normalized.ends_with(".local")
        || normalized == "example.com"
        || normalized.ends_with(".example.com")
        || normalized == "example.net"
        || normalized.ends_with(".example.net")
        || normalized == "example.org"
        || normalized.ends_with(".example.org")
        || normalized.ends_with(".example")
        || normalized.ends_with(".invalid")
        || normalized.ends_with(".test")
        || is_placeholder_email_value(&normalized)
        || normalized
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback() || address.is_unspecified())
}

fn validate_email_settings(
    email: &EmailSettings,
    production: bool,
) -> Result<(), serde_json::Error> {
    if !email.enabled || email.provider != EmailProvider::Smtp {
        return Ok(());
    }

    let smtp_host = email.smtp.host.trim();
    if smtp_host.is_empty() {
        return Err(settings_validation_error(
            "rustok.email.smtp.host must be configured when SMTP email is enabled",
        ));
    }
    if email.smtp.port == 0 {
        return Err(settings_validation_error(
            "rustok.email.smtp.port must be greater than zero",
        ));
    }

    if email
        .smtp
        .ca_pem
        .as_ref()
        .is_some_and(|pem| pem.trim().is_empty() || pem.len() > 64 * 1024)
    {
        return Err(settings_validation_error(
            "rustok.email.smtp.ca_pem must be a nonempty certificate of at most 64 KiB",
        ));
    }

    let username = email.smtp.username.trim();
    let password = email.smtp.password.trim();
    let username_configured = !email.smtp.username.is_empty();
    let password_configured = !email.smtp.password.is_empty();
    if username_configured != password_configured
        || (username_configured && (username.is_empty() || password.is_empty()))
    {
        return Err(settings_validation_error(
            "rustok.email.smtp.username and password must either both be set or both be empty",
        ));
    }

    let from = email.from.trim();
    let Some((_, sender_domain)) = from.rsplit_once('@') else {
        return Err(settings_validation_error(
            "rustok.email.from must contain a sender address with a domain",
        ));
    };
    let sender_domain = sender_domain
        .trim()
        .trim_end_matches('>')
        .trim_end_matches('.');
    if sender_domain.is_empty() {
        return Err(settings_validation_error(
            "rustok.email.from must contain a sender address with a domain",
        ));
    }

    let reset_url = url::Url::parse(email.reset_base_url.trim()).map_err(|_| {
        settings_validation_error("rustok.email.reset_base_url must be a valid absolute URL")
    })?;
    if reset_url.host_str().is_none()
        || !reset_url.username().is_empty()
        || reset_url.password().is_some()
    {
        return Err(settings_validation_error(
            "rustok.email.reset_base_url must have a host and must not contain credentials",
        ));
    }

    // SMTP is a non-special URL scheme: without an explicit slash a bare
    // hostname has an empty path, not "/". Append our own slash so a
    // hostname passes, but a caller-supplied path is still rejected.
    let smtp_url = url::Url::parse(&format!("smtp://{smtp_host}/")).map_err(|_| {
        settings_validation_error("rustok.email.smtp.host must be a hostname, not a URL")
    })?;
    if smtp_url.host_str().is_none()
        || smtp_url.port().is_some()
        || smtp_url.path() != "/"
        || !smtp_url.username().is_empty()
        || smtp_url.password().is_some()
        || smtp_url.query().is_some()
        || smtp_url.fragment().is_some()
    {
        return Err(settings_validation_error(
            "rustok.email.smtp.host must contain only a hostname; configure the port separately",
        ));
    }

    if production {
        if reset_url.scheme() != "https" {
            return Err(settings_validation_error(
                "production rustok.email.reset_base_url must use HTTPS",
            ));
        }
        if is_placeholder_email_value(from)
            || is_local_or_placeholder_email_host(smtp_url.host_str().unwrap_or_default())
            || is_local_or_placeholder_email_host(sender_domain)
            || is_local_or_placeholder_email_host(reset_url.host_str().unwrap_or_default())
        {
            return Err(settings_validation_error(
                "production SMTP host, sender domain, and reset URL must not use local or reserved example hosts",
            ));
        }
        if is_placeholder_email_value(username) || is_placeholder_email_value(password) {
            return Err(settings_validation_error(
                "production SMTP credentials must not contain placeholder values",
            ));
        }
    }

    Ok(())
}

fn email_delivery_is_disabled(settings: &EmailSettings) -> bool {
    matches!(settings.provider, EmailProvider::None)
        || matches!(settings.provider, EmailProvider::Smtp) && !settings.enabled
}

/// Canonical deployment environment selector.
///
/// `RUSTOK_ENV` is canonical; `RUST_ENV` and `APP_ENV` are compatibility
/// aliases. All present aliases must agree, otherwise config-file selection
/// and production security gates could silently disagree.
fn normalize_environment_value(
    key: &str,
    value: Result<String, std::env::VarError>,
) -> Result<Option<String>, String> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{key} must be valid UTF-8")),
    }
}

pub(crate) fn resolve_environment_name() -> Result<String, String> {
    let mut values = Vec::with_capacity(3);
    for key in ["RUSTOK_ENV", "RUST_ENV", "APP_ENV"] {
        values.push((key, normalize_environment_value(key, std::env::var(key))?));
    }
    resolve_environment_from(values)
}

fn resolve_environment_from(
    values: impl IntoIterator<Item = (&'static str, Option<String>)>,
) -> Result<String, String> {
    let mut selected: Option<(&'static str, String)> = None;
    for (key, value) in values {
        let Some(value) = value else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        {
            return Err(format!(
                "{key} must be a simple environment name containing only ASCII letters, digits, '-' or '_'"
            ));
        }
        let normalized = value.to_ascii_lowercase();
        if let Some((selected_key, selected_value)) = selected.as_ref()
            && *selected_value != normalized
        {
            return Err(format!(
                "{key} conflicts with {selected_key}; environment aliases must select the same deployment environment"
            ));
        }
        selected = Some((key, normalized));
    }
    Ok(selected.map(|(_, value)| value).unwrap_or_else(|| {
        if cfg!(debug_assertions) {
            "development".to_string()
        } else {
            "production".to_string()
        }
    }))
}

pub(crate) fn is_production_environment() -> bool {
    match resolve_environment_name() {
        Ok(environment) => matches!(environment.as_str(), "prod" | "production"),
        // Conflicting selectors are rejected by host startup. Any earlier
        // consumer fails closed into the production security posture.
        Err(_) => true,
    }
}

/// Whether this binary must enforce production-grade security defaults.
///
/// Release binaries are treated as production by host startup even when the
/// selected runtime environment is named "staging" or is not explicitly set.
/// Security-sensitive middleware must use this predicate rather than the
/// environment label alone.
pub(crate) fn is_production_security_mode() -> bool {
    production_security_mode_for(is_production_environment(), cfg!(debug_assertions))
}

fn production_security_mode_for(environment_is_production: bool, debug_assertions: bool) -> bool {
    environment_is_production || !debug_assertions
}

fn email_disabled_production_override_enabled() -> bool {
    std::env::var("RUSTOK_EMAIL_ALLOW_DISABLED_IN_PRODUCTION")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{
        CacheDeploymentMode, EmailProvider, EmailSettings, EventDeliveryProfile,
        GuardrailRolloutMode, MAX_REMOTE_EXECUTOR_TIMING_MS, RateLimitBackendKind,
        RegistryRemoteExecutorSettings, RuntimeHostMode, RuntimeSettings, RustokSettings,
        TenantFallbackMode, TenantResolutionMode, TenantRuntimeProfile, TenantSettings,
        TenantSettingsError, validate_email_settings,
    };
    use std::sync::{Mutex, OnceLock};
    use uuid::Uuid;

    const EVENT_DELIVERY_PROFILE_ENV: &str = "RUSTOK_EVENT_DELIVERY_PROFILE";
    const EVENT_TRANSPORT_ENV: &str = EVENT_DELIVERY_PROFILE_ENV;
    const RUNTIME_HOST_MODE_ENV: &str = "RUSTOK_RUNTIME_HOST_MODE";
    const RUSTOK_REDIS_URL_ENV: &str = "RUSTOK_REDIS_URL";
    const REDIS_URL_ENV: &str = "REDIS_URL";
    const RUSTOK_ENV_ENV: &str = "RUSTOK_ENV";
    const RUST_ENV_ENV: &str = "RUST_ENV";
    const APP_ENV_ENV: &str = "APP_ENV";
    const EMAIL_ENV_KEYS: &[&str] = &[
        "RUSTOK_EMAIL_DURABLE_AUTH_RECOVERY_ENABLED",
        "EMAIL_ENABLED",
        "EMAIL_PROVIDER",
        "EMAIL_FROM",
        "RESET_BASE_URL",
        "SMTP_HOST",
        "SMTP_PORT",
        "SMTP_USERNAME",
        "SMTP_PASSWORD",
    ];
    const EMAIL_DISABLED_PROD_OVERRIDE_ENV: &str = "RUSTOK_EMAIL_ALLOW_DISABLED_IN_PRODUCTION";

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn clear(key: &'static str) -> Self {
            let original = std::env::var(key).ok();
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, original }
        }

        fn set(key: &'static str, value: &str) -> Self {
            let original = std::env::var(key).ok();
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.original {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    fn clear_email_environment() -> Vec<EnvVarGuard> {
        EMAIL_ENV_KEYS
            .iter()
            .copied()
            .map(EnvVarGuard::clear)
            .collect()
    }

    #[test]
    fn debug_output_redacts_secret_configuration_values() {
        let mut settings = RustokSettings::default();
        settings.cache.redis_url =
            Some("redis://cache-user:redis-password@cache.example/0".to_string());
        settings.registry.remote_executor.shared_token = Some("runner-shared-secret".to_string());
        settings.email.smtp.username = "smtp-user-secret".to_string();
        settings.email.smtp.password = "smtp-password-secret".to_string();
        settings.search.url = "https://search-user:search-password@search.example".to_string();
        settings.search.api_key = Some("search-api-secret".to_string());
        settings.events.iggy.external.username = "iggy-user-secret".to_string();
        settings.events.iggy.external.password = "iggy-password-secret".to_string();
        settings
            .events
            .iggy
            .bundled
            .arguments
            .push("--token=bundled-argument-secret".to_string());
        settings.events.iggy.bundled.environment.insert(
            "PRIVATE_ENV".to_string(),
            "bundled-environment-secret".to_string(),
        );

        let debug = format!("{settings:?}");
        for secret in [
            "redis-password",
            "cache-user",
            "runner-shared-secret",
            "smtp-user-secret",
            "smtp-password-secret",
            "search-user",
            "search-password",
            "search-api-secret",
            "iggy-user-secret",
            "iggy-password-secret",
            "bundled-argument-secret",
            "bundled-environment-secret",
        ] {
            assert!(
                !debug.contains(secret),
                "Debug output leaked {secret}: {debug}"
            );
        }
    }

    #[test]
    fn reads_delivery_profile_from_config() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_DELIVERY_PROFILE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        for profile in [EventDeliveryProfile::Outbox, EventDeliveryProfile::Iggy] {
            let raw = serde_json::json!({
                "rustok": {
                    "events": {
                        "delivery_profile": profile.as_str()
                    }
                }
            });
            let settings = RustokSettings::from_settings(&Some(raw)).expect("settings parsed");
            assert_eq!(settings.events.delivery_profile, profile);
        }
    }

    #[test]
    fn defaults_delivery_profile_to_outbox() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_DELIVERY_PROFILE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let settings = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect("settings parsed");
        assert_eq!(
            settings.events.delivery_profile,
            EventDeliveryProfile::Outbox
        );
    }

    #[test]
    fn rejects_removed_memory_delivery_profile() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::set(EVENT_DELIVERY_PROFILE_ENV, "memory");
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let error = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect_err("removed delivery profile must fail");
        assert!(error.to_string().contains("outbox or iggy"));
    }

    #[test]
    fn rejects_invalid_env_delivery_profile() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::set(EVENT_DELIVERY_PROFILE_ENV, "broken");
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let err = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect_err("delivery profile should fail");
        assert!(
            err.to_string()
                .contains("Invalid RUSTOK_EVENT_DELIVERY_PROFILE='broken'")
        );
    }

    #[test]
    fn legacy_delivery_profile_cannot_be_selected_at_bootstrap() {
        let config = serde_json::json!({ "delivery_profile": "outbox_iggy" });
        let error = serde_json::from_value::<super::EventSettings>(config)
            .expect_err("deployment settings must reject the retired profile");
        assert!(error.to_string().contains("unknown variant `outbox_iggy`"));

        let error = super::parse_event_delivery_profile("outbox_iggy")
            .expect_err("the environment override must reject the retired profile");
        assert!(error.to_string().contains("outbox or iggy"));
    }

    #[test]
    fn reads_relay_defaults_from_config() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_DELIVERY_PROFILE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let settings = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect("settings parsed");
        assert_eq!(settings.events.channel_capacity, 128);
        assert_eq!(settings.events.relay_retry_policy.max_attempts, 5);
        assert_eq!(settings.events.relay_retry_policy.base_backoff_ms, 1_000);
        assert_eq!(settings.events.relay_retry_policy.max_backoff_ms, 60_000);
        assert!(settings.events.dlq.enabled);
        assert_eq!(settings.events.dlq.max_attempts, 10);
    }

    #[test]
    fn rejects_non_positive_retry_and_dlq_attempts() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_DELIVERY_PROFILE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let bad_retry = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_retry_policy": { "max_attempts": 0 }
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(bad_retry)).expect_err("retry validation expected");
        assert!(
            err.to_string()
                .contains("relay_retry_policy.max_attempts must be > 0")
        );

        let bad_dlq = serde_json::json!({
            "rustok": {
                "events": {
                    "dlq": { "max_attempts": 0 }
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(bad_dlq)).expect_err("dlq validation expected");
        assert!(err.to_string().contains("dlq.max_attempts must be > 0"));
    }

    #[test]
    fn rejects_disabled_smtp_email_in_production_without_override() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _app_env_guard = EnvVarGuard::clear(APP_ENV_ENV);
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);
        let _rust_env_guard = EnvVarGuard::set(RUST_ENV_ENV, "production");

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "provider": "smtp",
                    "enabled": false
                }
            }
        });

        let err = RustokSettings::from_settings(&Some(raw)).expect_err("email validation");
        assert!(
            err.to_string()
                .contains("rustok.email is disabled in production")
        );
    }

    #[test]
    fn rejects_none_email_provider_in_production_without_override() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _rust_env_guard = EnvVarGuard::clear(RUST_ENV_ENV);
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);
        let _app_env_guard = EnvVarGuard::set(APP_ENV_ENV, "prod");

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "provider": "none"
                }
            }
        });

        let err = RustokSettings::from_settings(&Some(raw)).expect_err("email validation");
        assert!(
            err.to_string()
                .contains("rustok.email is disabled in production")
        );
    }

    #[test]
    fn email_verification_requires_an_enabled_smtp_delivery_provider() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env = EnvVarGuard::set(RUSTOK_ENV_ENV, "development");
        let _rust_env = EnvVarGuard::set(RUST_ENV_ENV, "development");
        let _app_env = EnvVarGuard::set(APP_ENV_ENV, "development");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);

        for email in [
            serde_json::json!({ "enabled": false, "provider": "smtp" }),
            serde_json::json!({ "enabled": true, "provider": "none" }),
        ] {
            let raw = serde_json::json!({
                "rustok": {
                    "features": { "email_verification": true },
                    "email": email
                }
            });
            let error = RustokSettings::from_settings(&Some(raw))
                .expect_err("email verification without a delivery provider must fail closed");
            assert!(
                error.to_string().contains(
                    "rustok.features.email_verification=true requires rustok.email.enabled=true and rustok.email.provider=smtp"
                ),
                "{error}"
            );
        }

        let enabled_smtp = serde_json::json!({
            "rustok": {
                "features": { "email_verification": true },
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "from": "no-reply@dev.internal",
                    "reset_base_url": "http://localhost:3000/reset-password",
                    "smtp": { "host": "localhost", "port": 2525 }
                }
            }
        });
        RustokSettings::from_settings(&Some(enabled_smtp))
            .expect("enabled SMTP must satisfy the email-verification dependency");
    }

    #[test]
    fn accepts_enabled_smtp_email_in_production() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _rust_env_guard = EnvVarGuard::clear(RUST_ENV_ENV);
        let _app_env_guard = EnvVarGuard::set(APP_ENV_ENV, "production");
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "from": "no-reply@company.com",
                    "reset_base_url": "https://admin.company.com/reset-password",
                    "smtp": {
                        "host": "smtp.company.com",
                        "port": 587,
                        "username": "mailer",
                        "password": "strong-smtp-secret"
                    }
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("settings parsed");
        assert_eq!(settings.email.provider, EmailProvider::Smtp);
        assert!(settings.email.enabled);
    }

    #[test]
    fn durable_auth_recovery_switch_is_explicit_and_defaults_off() {
        assert!(!super::EmailSettings::default().durable_auth_recovery_enabled);
        let legacy: super::EmailSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!legacy.durable_auth_recovery_enabled);
        let selected: super::EmailSettings = serde_json::from_value(serde_json::json!({
            "durable_auth_recovery_enabled": true,
        }))
        .unwrap();
        assert!(selected.durable_auth_recovery_enabled);
    }

    #[test]
    fn email_environment_variables_override_yaml_settings() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _rustok_env = EnvVarGuard::set(RUSTOK_ENV_ENV, "development");
        let _rust_env = EnvVarGuard::set(RUST_ENV_ENV, "development");
        let _app_env = EnvVarGuard::set(APP_ENV_ENV, "development");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _email_env = clear_email_environment();
        let _durable = EnvVarGuard::set("RUSTOK_EMAIL_DURABLE_AUTH_RECOVERY_ENABLED", "true");
        let _enabled = EnvVarGuard::set("EMAIL_ENABLED", "yes");
        let _provider = EnvVarGuard::set("EMAIL_PROVIDER", "smtp");
        let _from = EnvVarGuard::set("EMAIL_FROM", "no-reply@dev.internal");
        let _reset = EnvVarGuard::set("RESET_BASE_URL", "http://localhost:3000/reset-password");
        let _host = EnvVarGuard::set("SMTP_HOST", "smtp.dev.internal");
        let _port = EnvVarGuard::set("SMTP_PORT", "2525");
        let _username = EnvVarGuard::set("SMTP_USERNAME", "mailer");
        let _password = EnvVarGuard::set("SMTP_PASSWORD", "smtp-secret");

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": false,
                    "provider": "none",
                    "from": "old@example.invalid",
                    "reset_base_url": "http://old.invalid/reset",
                    "smtp": {
                        "host": "old.invalid",
                        "port": 25,
                        "username": "",
                        "password": ""
                    }
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("settings parsed");
        assert!(settings.email.enabled);
        assert_eq!(settings.email.provider, EmailProvider::Smtp);
        assert!(settings.email.durable_auth_recovery_enabled);
        assert_eq!(settings.email.from, "no-reply@dev.internal");
        assert_eq!(
            settings.email.reset_base_url,
            "http://localhost:3000/reset-password"
        );
        assert_eq!(settings.email.smtp.host, "smtp.dev.internal");
        assert_eq!(settings.email.smtp.port, 2525);
        assert_eq!(settings.email.smtp.username, "mailer");
        assert_eq!(settings.email.smtp.password, "smtp-secret");
    }

    #[test]
    fn smtp_settings_accept_bare_hosts_but_reject_url_components() {
        let mut email = EmailSettings::default();
        email.enabled = true;
        email.provider = EmailProvider::Smtp;
        email.from = "mailer@pilot.example.invalid".into();
        email.reset_base_url = "https://pilot.example.invalid/reset".into();
        for host in ["localhost", "127.0.0.1", "smtp.dev.internal"] {
            email.smtp.host = host.into();
            validate_email_settings(&email, false).expect("valid SMTP hostname");
        }
        for host in [
            "localhost:2525",
            "localhost/",
            "localhost/path",
            "user@localhost",
            "localhost?value=1",
            "localhost#fragment",
        ] {
            email.smtp.host = host.into();
            assert!(validate_email_settings(&email, false).is_err(), "{host}");
        }
    }

    #[test]
    fn email_environment_overrides_reject_invalid_values() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _rustok_env = EnvVarGuard::set(RUSTOK_ENV_ENV, "development");
        let _rust_env = EnvVarGuard::set(RUST_ENV_ENV, "development");
        let _app_env = EnvVarGuard::set(APP_ENV_ENV, "development");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _email_env = clear_email_environment();

        {
            let _enabled = EnvVarGuard::set("EMAIL_ENABLED", "sometimes");
            let error = RustokSettings::from_settings(&None)
                .expect_err("invalid boolean override must be rejected");
            assert!(error.to_string().contains("EMAIL_ENABLED"));
        }
        {
            let _provider = EnvVarGuard::set("EMAIL_PROVIDER", "sendgrid");
            let error = RustokSettings::from_settings(&None)
                .expect_err("unsupported email provider must be rejected");
            assert!(error.to_string().contains("EMAIL_PROVIDER"));
        }
        {
            let _port = EnvVarGuard::set("SMTP_PORT", "0");
            let error =
                RustokSettings::from_settings(&None).expect_err("zero SMTP port must be rejected");
            assert!(error.to_string().contains("SMTP_PORT"));
        }
    }

    #[test]
    fn enabled_smtp_rejects_whitespace_only_auth_credentials() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _rustok_env = EnvVarGuard::set(RUSTOK_ENV_ENV, "development");
        let _rust_env = EnvVarGuard::set(RUST_ENV_ENV, "development");
        let _app_env = EnvVarGuard::set(APP_ENV_ENV, "development");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _email_env = clear_email_environment();

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "smtp": {
                        "host": "localhost",
                        "port": 1025,
                        "username": "   ",
                        "password": "   "
                    }
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(raw)).expect_err(
            "whitespace-only SMTP credentials must not be treated as unauthenticated relay",
        );
        assert!(
            error
                .to_string()
                .contains("must either both be set or both be empty")
        );
    }

    #[test]
    fn production_email_rejects_placeholder_hosts_and_credentials() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _rust_env_guard = EnvVarGuard::clear(RUST_ENV_ENV);
        let _app_env_guard = EnvVarGuard::set(APP_ENV_ENV, "production");
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);
        let _email_env = clear_email_environment();

        let placeholder_hosts = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "from": "no-reply@example.com",
                    "reset_base_url": "https://admin.example.com/reset-password",
                    "smtp": {
                        "host": "smtp.example.com",
                        "port": 587,
                        "username": "mailer",
                        "password": "strong-smtp-secret"
                    }
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(placeholder_hosts))
            .expect_err("reserved example hosts must be rejected");
        assert!(error.to_string().contains("reserved example hosts"));

        let placeholder_credentials = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "from": "no-reply@company.com",
                    "reset_base_url": "https://admin.company.com/reset-password",
                    "smtp": {
                        "host": "smtp.company.com",
                        "port": 587,
                        "username": "CHANGE_ME",
                        "password": "CHANGE_ME"
                    }
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(placeholder_credentials))
            .expect_err("placeholder SMTP credentials must be rejected");
        assert!(error.to_string().contains("placeholder values"));
    }

    #[test]
    fn production_email_requires_https_reset_url() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _rust_env_guard = EnvVarGuard::clear(RUST_ENV_ENV);
        let _app_env_guard = EnvVarGuard::set(APP_ENV_ENV, "production");
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);
        let _email_env = clear_email_environment();

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "enabled": true,
                    "provider": "smtp",
                    "from": "no-reply@company.com",
                    "reset_base_url": "http://admin.company.com/reset-password",
                    "smtp": {
                        "host": "smtp.company.com",
                        "port": 587
                    }
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(raw))
            .expect_err("production password reset URLs must use HTTPS");
        assert!(error.to_string().contains("must use HTTPS"));
    }

    #[test]
    fn accepts_disabled_email_in_production_with_config_override() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _app_env_guard = EnvVarGuard::clear(APP_ENV_ENV);
        let _override_guard = EnvVarGuard::clear(EMAIL_DISABLED_PROD_OVERRIDE_ENV);
        let _rust_env_guard = EnvVarGuard::set(RUST_ENV_ENV, "production");

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "provider": "none",
                    "allow_disabled_in_production": true
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("settings parsed");
        assert_eq!(settings.email.provider, EmailProvider::None);
        assert!(settings.email.allow_disabled_in_production);
    }

    #[test]
    fn accepts_disabled_email_in_production_with_env_override() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::clear(RUSTOK_ENV_ENV);
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let _app_env_guard = EnvVarGuard::clear(APP_ENV_ENV);
        let _rust_env_guard = EnvVarGuard::set(RUST_ENV_ENV, "production");
        let _override_guard = EnvVarGuard::set(EMAIL_DISABLED_PROD_OVERRIDE_ENV, "true");

        let raw = serde_json::json!({
            "rustok": {
                "email": {
                    "provider": "none"
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("settings parsed");
        assert_eq!(settings.email.provider, EmailProvider::None);
    }

    #[test]
    fn rejects_zero_event_channel_capacity() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "events": {
                    "channel_capacity": 0
                }
            }
        });

        let err = RustokSettings::from_settings(&Some(raw)).expect_err("capacity validation");
        assert!(
            err.to_string()
                .contains("rustok.events.channel_capacity must be between 1 and")
        );
    }

    #[test]
    fn rejects_zero_event_relay_interval_to_prevent_busy_polling() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_interval_ms": 0
                }
            }
        });

        let err = RustokSettings::from_settings(&Some(raw))
            .expect_err("zero relay interval must not start a busy polling worker");
        assert!(
            err.to_string()
                .contains("rustok.events.relay_interval_ms must be between 1 and")
        );
    }

    #[test]
    fn rejects_zero_event_backpressure_warning_threshold() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let raw = serde_json::json!({
            "rustok": {
                "events": {
                    "backpressure": {
                        "enabled": true,
                        "warning_threshold": 0.0
                    }
                }
            }
        });
        let err = RustokSettings::from_settings(&Some(raw))
            .expect_err("warning threshold must be strictly positive");
        assert!(err.to_string().contains("warning_threshold"), "{err}");
    }

    #[test]
    fn rejects_zero_or_inverted_event_retry_backoff() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        for (base_ms, max_ms) in [(0, 1000), (1000, 0), (2000, 1000)] {
            let raw = serde_json::json!({
                "rustok": {
                    "events": {
                        "relay_retry_policy": {
                            "base_backoff_ms": base_ms,
                            "max_backoff_ms": max_ms
                        }
                    }
                }
            });
            let err = RustokSettings::from_settings(&Some(raw))
                .expect_err("relay retry bounds must prevent busy or inverted backoff");
            assert!(
                err.to_string().contains("base_backoff_ms"),
                "{base_ms}..{max_ms}: {err}"
            );
        }

        let equal = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_retry_policy": {
                        "base_backoff_ms": 100,
                        "max_backoff_ms": 100
                    }
                }
            }
        });
        RustokSettings::from_settings(&Some(equal))
            .expect("equal positive backoff bounds must be accepted");
    }

    #[test]
    fn rejects_event_relay_durations_outside_runtime_ranges() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let oversized_channel = serde_json::json!({
            "rustok": {
                "events": {
                    "channel_capacity": usize::MAX
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_channel))
            .expect_err("event channel capacity must remain bounded");
        assert!(
            error
                .to_string()
                .contains("channel_capacity must be between")
        );

        let oversized_batch = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_batch_size": u64::MAX
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_batch))
            .expect_err("relay batch must remain bounded");
        assert!(
            error
                .to_string()
                .contains("relay_batch_size must be between")
        );

        let oversized_concurrency = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_max_concurrency": usize::MAX
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_concurrency))
            .expect_err("relay concurrency must remain bounded");
        assert!(
            error
                .to_string()
                .contains("relay_max_concurrency must be between")
        );

        let oversized_backoff = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_retry_policy": {
                        "base_backoff_ms": 1,
                        "max_backoff_ms": u64::MAX
                    }
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_backoff))
            .expect_err("backoff must remain bounded");
        assert!(error.to_string().contains("max_backoff_ms <="));

        let oversized_claim = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_claim_ttl_ms": u64::MAX
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_claim))
            .expect_err("claim lease must remain bounded");
        assert!(
            error
                .to_string()
                .contains("relay_claim_ttl_ms must be between")
        );

        let oversized_interval = serde_json::json!({
            "rustok": {
                "events": {
                    "relay_interval_ms": u64::MAX
                }
            }
        });
        let error = RustokSettings::from_settings(&Some(oversized_interval))
            .expect_err("relay polling must remain bounded");
        assert!(
            error
                .to_string()
                .contains("relay_interval_ms must be between")
        );
    }

    #[test]
    fn rejects_disabled_rate_limiting_in_production_security_mode() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _email_env = clear_email_environment();
        let _rustok_env_guard = EnvVarGuard::set(RUSTOK_ENV_ENV, "production");
        let _rust_env_guard = EnvVarGuard::set(RUST_ENV_ENV, "production");
        let _app_env_guard = EnvVarGuard::set(APP_ENV_ENV, "production");
        let _transport_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _runtime_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "email": { "allow_disabled_in_production": true },
                "rate_limit": { "enabled": false }
            }
        });
        let error = RustokSettings::from_settings(&Some(raw))
            .expect_err("production security mode must not permit unthrottled credential surfaces");

        assert!(
            error
                .to_string()
                .contains("rustok.rate_limit.enabled=false")
        );
    }

    #[test]
    fn reads_rate_limit_backend_defaults() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let settings =
            RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} }))).unwrap();

        assert_eq!(settings.rate_limit.backend, RateLimitBackendKind::Memory);
        assert_eq!(settings.rate_limit.redis_key_prefix, "rate-limit:v1");
        assert_eq!(settings.rate_limit.oauth_requests_per_minute, 30);
        assert_eq!(settings.rate_limit.oauth_burst, 5);
        assert!(settings.rate_limit.trusted_auth_dimensions);
        assert_eq!(settings.events.channel_capacity, 128);
        assert_eq!(settings.events.relay_interval_ms, 1_000);
        assert_eq!(settings.email.from, "no-reply@rustok.local");
        assert_eq!(
            settings.email.reset_base_url,
            "http://localhost:3000/reset-password"
        );
        assert_eq!(
            settings.runtime.guardrails.rollout,
            GuardrailRolloutMode::Enforce
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .api_warning_entries,
            5_000
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .api_critical_entries,
            20_000
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .auth_warning_entries,
            1_000
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .auth_critical_entries,
            5_000
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .oauth_warning_entries,
            1_000
        );
        assert_eq!(
            settings
                .runtime
                .guardrails
                .rate_limit_memory_thresholds
                .oauth_critical_entries,
            5_000
        );
        assert_eq!(settings.search.reindex.parallelism, 4);
        assert_eq!(settings.search.reindex.entity_budget, 500);
        assert_eq!(settings.search.reindex.yield_every, 50);
        assert_eq!(settings.readiness.outbox_max_pending_lag_seconds, 300);
        assert_eq!(settings.readiness.search_max_lag_seconds, 300);
    }

    #[test]
    fn rejects_zero_readiness_lag_thresholds() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "readiness": {
                    "outbox_max_pending_lag_seconds": 0
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(raw)).expect_err("readiness validation expected");
        assert!(
            err.to_string()
                .contains("rustok.readiness.outbox_max_pending_lag_seconds must be > 0")
        );

        let raw = serde_json::json!({
            "rustok": {
                "readiness": {
                    "search_max_lag_seconds": 0
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(raw)).expect_err("readiness validation expected");
        assert!(
            err.to_string()
                .contains("rustok.readiness.search_max_lag_seconds must be > 0")
        );
    }

    #[test]
    fn rejects_zero_search_reindex_budget_values() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "search": {
                    "reindex": {
                        "parallelism": 0
                    }
                }
            }
        });

        let err = RustokSettings::from_settings(&Some(raw)).expect_err("search reindex validation");
        assert!(
            err.to_string()
                .contains("rustok.search.reindex.parallelism must be > 0")
        );
    }

    #[test]
    fn rejects_invalid_runtime_guardrail_thresholds() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "runtime": {
                    "guardrails": {
                        "rate_limit_memory_thresholds": {
                            "auth_warning_entries": 100,
                            "auth_critical_entries": 100
                        }
                    }
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(raw)).expect_err("guardrail validation expected");
        assert!(err.to_string().contains(
            "rustok.runtime.guardrails.rate_limit_memory_thresholds.auth.critical_entries must be > warning_entries"
        ));
    }

    #[test]
    fn parses_registry_only_runtime_host_mode() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "runtime": {
                    "host_mode": "registry_only"
                }
            }
        });

        let settings =
            RustokSettings::from_settings(&Some(raw)).expect("registry-only settings parse");
        assert!(settings.runtime.is_registry_only());
    }

    #[test]
    fn env_overrides_runtime_host_mode() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::set(RUNTIME_HOST_MODE_ENV, "registry_only");
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let settings = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect("runtime host mode env override parse");

        assert!(settings.runtime.is_registry_only());
    }

    #[test]
    fn http_serving_predicate_excludes_non_serving_host_modes() {
        for (host_mode, expected) in [
            (RuntimeHostMode::Full, true),
            (RuntimeHostMode::Api, true),
            (RuntimeHostMode::AdminSsr, true),
            (RuntimeHostMode::StorefrontSsr, true),
            (RuntimeHostMode::Worker, false),
            (RuntimeHostMode::RegistryOnly, false),
        ] {
            let settings = RuntimeSettings {
                host_mode,
                ..RuntimeSettings::default()
            };
            assert_eq!(settings.serves_http(), expected, "{host_mode:?}");
        }
    }

    #[test]
    fn parses_worker_runtime_host_mode() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "runtime": {
                    "host_mode": "worker"
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("worker settings parse");
        assert!(settings.runtime.is_worker_only());
        assert!(!settings.runtime.is_registry_only());
    }

    #[test]
    fn surface_runtime_modes_skip_background_workers() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        for host_mode in ["api", "admin_ssr", "storefront_ssr"] {
            let settings = RustokSettings::from_settings(&Some(serde_json::json!({
                "rustok": { "runtime": { "host_mode": host_mode } }
            })))
            .expect("surface host mode parse");

            assert!(!settings.runtime.runs_background_workers());
        }
    }

    #[test]
    fn rejects_invalid_runtime_host_mode_env_override() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::set(RUNTIME_HOST_MODE_ENV, "broken");
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let err = RustokSettings::from_settings(&Some(serde_json::json!({ "rustok": {} })))
            .expect_err("invalid host mode env override expected");
        assert!(err.to_string().contains(
            "invalid RUSTOK_RUNTIME_HOST_MODE `broken`; expected `full`, `registry_only`, `api`, `admin_ssr`, `storefront_ssr`, or `worker`"
        ));
    }

    #[test]
    fn explicit_cache_memory_mode_ignores_environment_and_rejects_redis_rate_limit() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _event = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis = EnvVarGuard::set(RUSTOK_REDIS_URL_ENV, "redis://localhost:6379/0");
        let _generic = EnvVarGuard::clear(REDIS_URL_ENV);
        let raw = |cache, rate_limit| {
            Some(serde_json::json!({
                "rustok": {"cache": cache, "rate_limit": rate_limit}
            }))
        };
        let settings = RustokSettings::from_settings(&raw(
            serde_json::json!({"mode": "memory"}),
            serde_json::json!({"enabled": false}),
        ))
        .unwrap();
        assert_eq!(settings.cache.mode, CacheDeploymentMode::Memory);
        assert!(
            settings
                .cache
                .mode
                .resolve_url(settings.cache.redis_url.as_deref())
                .is_none()
        );

        for (cache, rate_limit) in [
            (
                serde_json::json!({"mode": "memory", "redis_url": "redis://localhost:6379/0"}),
                serde_json::json!({"enabled": false}),
            ),
            (
                serde_json::json!({"mode": "memory"}),
                serde_json::json!({"enabled": true, "backend": "redis"}),
            ),
        ] {
            assert!(
                RustokSettings::from_settings(&raw(cache, rate_limit))
                    .unwrap_err()
                    .to_string()
                    .contains("contradicts")
            );
        }
    }

    #[test]
    fn explicit_redis_mode_requires_target_even_when_rate_limiting_is_disabled() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _event = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _generic = EnvVarGuard::clear(REDIS_URL_ENV);
        let raw = Some(serde_json::json!({
            "rustok": {"cache": {"mode": "redis"}, "rate_limit": {"enabled": false}}
        }));
        let error = RustokSettings::from_settings(&raw).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("rustok.cache.mode=redis requires")
        );
    }

    #[test]
    fn rejects_enabled_redis_rate_limit_without_redis_url() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "rate_limit": {
                    "enabled": true,
                    "backend": "redis"
                }
            }
        });

        let err =
            RustokSettings::from_settings(&Some(raw)).expect_err("redis URL validation expected");
        assert!(
            err.to_string()
                .contains("rustok.rate_limit.backend=redis requires rustok.cache.redis_url, RUSTOK_REDIS_URL or REDIS_URL")
        );
    }

    #[test]
    fn allows_enabled_redis_rate_limit_with_redis_url() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::set(RUSTOK_REDIS_URL_ENV, "redis://localhost:6379/0");
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "rate_limit": {
                    "enabled": true,
                    "backend": "redis",
                    "redis_key_prefix": "rate-limit:v1"
                }
            }
        });

        let settings = RustokSettings::from_settings(&Some(raw)).expect("redis settings parse");
        assert_eq!(settings.rate_limit.backend, RateLimitBackendKind::Redis);
    }
    #[test]
    fn allows_enabled_redis_rate_limit_with_cache_configured_redis_url() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);

        let raw = serde_json::json!({
            "rustok": {
                "cache": {
                    "redis_url": "redis://localhost:6379/0"
                },
                "rate_limit": {
                    "enabled": true,
                    "backend": "redis"
                }
            }
        });

        let settings =
            RustokSettings::from_settings(&Some(raw)).expect("configured Redis URL is accepted");
        assert_eq!(
            settings.cache.redis_url.as_deref(),
            Some("redis://localhost:6379/0")
        );
        assert_eq!(settings.rate_limit.backend, RateLimitBackendKind::Redis);
    }

    #[test]
    fn tenant_resolution_mode_is_deserialized_strictly() {
        let raw = serde_json::json!({
            "rustok": { "tenant": { "resolution": "automatic" } }
        });
        let error = RustokSettings::from_settings(&Some(raw)).expect_err("unknown mode");
        assert!(error.to_string().contains("unknown variant"));
    }

    #[test]
    fn tenant_base_domains_use_the_same_canonical_hostname_as_routing() {
        let _guard = env_lock().lock().expect("env lock poisoned");
        let _env_guard = EnvVarGuard::clear(EVENT_TRANSPORT_ENV);
        let _host_mode_guard = EnvVarGuard::clear(RUNTIME_HOST_MODE_ENV);
        let _redis_guard = EnvVarGuard::clear(RUSTOK_REDIS_URL_ENV);
        let _redis_url_guard = EnvVarGuard::clear(REDIS_URL_ENV);
        let raw = |base_domains| {
            Some(serde_json::json!({
                "rustok": { "tenant": { "resolution": "subdomain", "base_domains": base_domains } }
            }))
        };
        let settings = RustokSettings::from_settings(&raw(vec![
            " EXAMPLE.Test. ",
            "another.test",
            "example.test",
        ]))
        .expect("valid subdomain settings");
        assert_eq!(
            settings.tenant.base_domains,
            ["another.test", "example.test"]
        );

        for malformed in ["example.test..", ".", " "] {
            let error = RustokSettings::from_settings(&raw(vec!["example.test", malformed]))
                .expect_err("malformed entries must not be rewritten or silently dropped");
            assert!(
                error
                    .to_string()
                    .contains("invalid rustok.tenant.base_domains")
            );
        }
    }

    #[test]
    fn tenant_policy_requires_profile_and_enabled_to_agree() {
        let mut settings = RustokSettings::default();
        settings.tenant.profile = TenantRuntimeProfile::SingleTenant;
        assert!(settings.tenant.validate().is_ok());
        settings.tenant.enabled = Some(true);
        assert_eq!(
            settings.tenant.validate(),
            Err(TenantSettingsError::ProfileEnabledMismatch {
                profile: TenantRuntimeProfile::SingleTenant,
                enabled: true,
            })
        );
        settings.tenant.enabled = Some(false);
        assert!(settings.tenant.validate().is_ok());

        let omitted: TenantSettings =
            serde_json::from_value(serde_json::json!({"profile": "single_tenant"})).unwrap();
        assert!(omitted.validate().is_ok());
        assert!(
            serde_json::to_value(omitted)
                .unwrap()
                .get("enabled")
                .is_none()
        );
        assert!(
            serde_json::from_value::<TenantSettings>(serde_json::json!({
                "profile": "single_tenant", "enabled": null
            }))
            .is_err()
        );
    }

    #[test]
    fn remote_executor_requires_bounded_timing_when_enabled() {
        let mut settings = RegistryRemoteExecutorSettings {
            enabled: true,
            ..Default::default()
        };
        assert!(settings.validate_timing().is_ok());
        for invalid in [0, MAX_REMOTE_EXECUTOR_TIMING_MS + 1, u64::MAX] {
            settings.lease_ttl_ms = invalid;
            assert!(settings.validate_timing().is_err());
            settings.lease_ttl_ms = 120_000;
            settings.requeue_scan_interval_ms = invalid;
            assert!(settings.validate_timing().is_err());
            settings.requeue_scan_interval_ms = 15_000;
        }
        settings.shared_token = Some("  \" \"  ".to_owned());
        assert!(settings.configured_runner_token().is_none());
        settings.shared_token = Some("  \"runner-token\"  ".to_owned());
        assert_eq!(settings.configured_runner_token(), Some("runner-token"));
        let raw = Some(serde_json::json!({
            "rustok": { "registry": { "remote_executor": {
                "enabled": true, "lease_ttl_ms": u64::MAX
            }}}
        }));
        assert!(
            RustokSettings::from_settings(&raw)
                .unwrap_err()
                .to_string()
                .contains("registry.remote_executor.lease_ttl_ms")
        );
    }

    #[test]
    fn tenant_policy_rejects_nil_default_when_it_is_routing_authority() {
        let mut settings = TenantSettings::default();
        settings.default_id = Uuid::nil();
        // Strict request-derived routing never selects this unused value.
        assert!(settings.validate().is_ok());
        settings.profile = TenantRuntimeProfile::SingleTenant;
        assert_eq!(
            settings.validate(),
            Err(TenantSettingsError::InvalidDefaultTenantId)
        );
        settings.profile = TenantRuntimeProfile::Development;
        settings.fallback_mode = TenantFallbackMode::DefaultTenant;
        assert_eq!(
            settings.validate(),
            Err(TenantSettingsError::InvalidDefaultTenantId)
        );
    }

    #[test]
    fn tenant_header_policy_cannot_reuse_channel_selectors() {
        let mut settings = TenantSettings::default();
        for header in [
            "X-Channel-ID",
            "x-channel-id",
            "X-CHANNEL-SLUG",
            "x-channel-slug",
        ] {
            settings.header_name = header.to_owned();
            assert_eq!(
                settings.validate(),
                Err(TenantSettingsError::ChannelSelectorHeaderReserved(
                    header.to_owned()
                ))
            );
        }
        settings.header_name = "X-Workspace-ID".into();
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn tenant_policy_accepts_domain_as_legacy_host_selector() {
        for input in ["host", "domain"] {
            let mode: TenantResolutionMode =
                serde_json::from_value(serde_json::json!(input)).expect("valid mode");
            assert_eq!(mode, TenantResolutionMode::Host);
            assert_eq!(serde_json::to_value(mode).unwrap(), "host");
        }
    }

    #[test]
    fn tenant_policy_rejects_fallback_outside_development_profile() {
        let mut settings = RustokSettings::default();
        settings.tenant.fallback_mode = TenantFallbackMode::DefaultTenant;
        assert_eq!(
            settings.tenant.validate(),
            Err(TenantSettingsError::FallbackRequiresDevelopmentProfile)
        );
    }

    #[test]
    fn tenant_policy_rejects_invalid_development_fallback_combination() {
        let mut settings = RustokSettings::default();
        settings.tenant.profile = TenantRuntimeProfile::Development;
        settings.tenant.resolution = TenantResolutionMode::Host;
        settings.tenant.fallback_mode = TenantFallbackMode::DefaultTenant;
        assert_eq!(
            settings.tenant.validate(),
            Err(TenantSettingsError::FallbackRequiresHeaderMode)
        );
    }

    #[test]
    fn tenant_policy_rejects_development_profile_in_production() {
        let mut settings = RustokSettings::default();
        settings.tenant.profile = TenantRuntimeProfile::Development;
        assert_eq!(
            settings.tenant.validate_for_environment(true),
            Err(TenantSettingsError::DevelopmentProfileForbiddenInProduction)
        );
    }

    #[test]
    fn tenant_policy_requires_subdomain_base_domains() {
        let mut settings = RustokSettings::default();
        settings.tenant.resolution = TenantResolutionMode::Subdomain;
        settings.tenant.base_domains.clear();
        assert_eq!(
            settings.tenant.validate(),
            Err(TenantSettingsError::MissingSubdomainBaseDomain)
        );
    }
    #[test]
    fn optional_environment_values_reject_non_unicode_values() {
        let error = super::optional_environment_value_from(
            "RUSTOK_RUNTIME_HOST_MODE",
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "invalid",
            ))),
        )
        .expect_err("non-Unicode runtime configuration must fail closed");
        assert!(error.to_string().contains("RUSTOK_RUNTIME_HOST_MODE"));
        assert!(error.to_string().contains("valid UTF-8"));

        assert_eq!(
            super::optional_environment_value_from(
                "RUSTOK_RUNTIME_HOST_MODE",
                Err(std::env::VarError::NotPresent),
            )
            .expect("missing optional setting"),
            None
        );
    }

    #[test]
    fn non_unicode_environment_alias_is_rejected_instead_of_ignored() {
        let error = super::normalize_environment_value(
            "RUSTOK_ENV",
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "invalid",
            ))),
        )
        .expect_err("non-Unicode environment selectors must fail closed");
        assert!(error.contains("RUSTOK_ENV"));
        assert!(error.contains("UTF-8"));
    }

    #[test]
    fn environment_aliases_must_agree() {
        let conflict = super::resolve_environment_from([
            ("RUSTOK_ENV", Some("production".to_string())),
            ("RUST_ENV", Some("development".to_string())),
            ("APP_ENV", None),
        ])
        .expect_err("conflicting aliases must fail");
        assert!(conflict.contains("conflicts"));

        let agreed = super::resolve_environment_from([
            ("RUSTOK_ENV", Some(" Production ".to_string())),
            ("RUST_ENV", Some("production".to_string())),
            ("APP_ENV", Some("PRODUCTION".to_string())),
        ])
        .expect("matching aliases are accepted");
        assert_eq!(agreed, "production");
    }

    #[test]
    fn environment_selector_rejects_path_like_names() {
        let error = super::resolve_environment_from([
            ("RUSTOK_ENV", Some("../production".to_string())),
            ("RUST_ENV", None),
            ("APP_ENV", None),
        ])
        .expect_err("path-like environment names must fail");
        assert!(error.contains("simple environment name"));
    }

    #[test]
    fn release_builds_keep_production_security_gates_even_with_nonproduction_labels() {
        assert!(!super::production_security_mode_for(false, true));
        assert!(super::production_security_mode_for(false, false));
        assert!(super::production_security_mode_for(true, true));
        assert!(super::production_security_mode_for(true, false));
    }

    #[test]
    fn production_environment_is_detected_from_rust_env() {
        let _guard = env_lock().lock().expect("env lock");
        let _prod = EnvVarGuard::set("RUST_ENV", "production");

        assert!(super::is_production_environment());
    }
}
