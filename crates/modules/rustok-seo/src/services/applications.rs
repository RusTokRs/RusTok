use std::sync::Arc;

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_api::JobContextPort;
use rustok_api::TenantContext;
use rustok_core::ModuleRuntimeExtensions;
use rustok_core::events::TransactionalEventBus;
use rustok_media_ports::MediaAssetReadPort;
use rustok_seo_targets::{
    GeneratedSeoMetadata, SeoTargetCapabilityKind, SeoTargetRegistry, SeoTargetRegistryEntry,
    SeoTargetSlug,
};

use crate::dto::{
    SeoBulkApplyInput, SeoBulkExportInput, SeoBulkImportInput, SeoBulkJobRecord, SeoBulkJobStatus,
    SeoBulkListInput, SeoBulkPage, SeoBulkSelectionInput, SeoBulkSelectionPreviewRecord,
    SeoCrossLinkSuggestionRecord, SeoDiagnosticsSummaryRecord, SeoIndexDeliveryStatusRecord,
    SeoIndexRepairReplayResultRecord, SeoMetaInput, SeoMetaRecord, SeoModuleSettings,
    SeoPageContext, SeoRedirectInput, SeoRedirectRecord, SeoRevisionRecord, SeoRobotsPreviewRecord,
    SeoSitemapJobRecord, SeoSitemapStatusRecord,
};
use crate::entities::{seo_bulk_job_artifact, seo_sitemap_file};
use crate::{SeoError, SeoResult, SeoWorkerAuthorization};

use super::SeoService;

/// Composition root for the focused SEO application services.
///
/// The underlying runtime remains shared so cross-cutting transactional helpers keep one
/// database connection, event bus, target registry, and optional media provider.
#[derive(Clone)]
pub struct SeoApplicationServices {
    runtime: SeoService,
}

impl SeoApplicationServices {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        registry: Arc<SeoTargetRegistry>,
    ) -> Self {
        Self {
            runtime: SeoService::new(db, event_bus, registry),
        }
    }

    pub fn from_runtime_extensions(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        extensions: &ModuleRuntimeExtensions,
    ) -> SeoResult<Self> {
        SeoService::from_runtime_extensions(db, event_bus, extensions)
            .map(|runtime| Self { runtime })
    }

    pub fn with_media_asset_read_port(self, port: Arc<dyn MediaAssetReadPort>) -> Self {
        Self {
            runtime: self.runtime.with_media_asset_read_port(port),
        }
    }

    /// Restore the original context when a queued job resumes.
    /// The normal server composition selects the factory from module extensions.
    pub fn with_job_context_port(self, port: Arc<dyn JobContextPort>) -> Self {
        Self {
            runtime: self.runtime.with_job_context_port(port),
        }
    }

    pub fn settings(&self) -> SeoSettingsService {
        SeoSettingsService::new(self.runtime.clone())
    }

    pub fn metadata(&self) -> SeoMetadataService {
        SeoMetadataService::new(self.runtime.clone())
    }

    pub fn routing(&self) -> SeoRoutingService {
        SeoRoutingService::new(self.runtime.clone())
    }

    pub fn redirects(&self) -> SeoRedirectService {
        SeoRedirectService::new(self.runtime.clone())
    }

    pub fn sitemaps(&self) -> SeoSitemapService {
        SeoSitemapService::new(self.runtime.clone())
    }

    pub fn bulk(&self) -> SeoBulkService {
        SeoBulkService::new(self.runtime.clone())
    }

    pub fn operations(&self) -> SeoOperationsService {
        SeoOperationsService::new(self.runtime.clone())
    }
}

/// Host-composed write capability for the SEO defaults form. Static settings
/// persistence remains with the platform module lifecycle owner.
#[async_trait::async_trait]
pub trait SeoDefaultsAdminWriter: Send + Sync {
    async fn save_defaults(
        &self,
        tenant: &TenantContext,
        auth: &rustok_api::AuthContext,
        input: SeoModuleSettings,
    ) -> Result<SeoModuleSettings, rustok_api::PortError>;
}

#[derive(Clone)]
pub struct SharedSeoDefaultsAdminWriter(pub Arc<dyn SeoDefaultsAdminWriter>);

#[derive(Clone)]
pub struct SeoSettingsService {
    runtime: SeoService,
}

impl SeoSettingsService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    pub async fn is_enabled(&self, tenant_id: Uuid) -> SeoResult<bool> {
        self.runtime.is_enabled(tenant_id).await
    }

    pub async fn load_settings(&self, tenant_id: Uuid) -> SeoResult<SeoModuleSettings> {
        self.runtime.load_settings(tenant_id).await
    }

    pub fn normalize_settings(settings: SeoModuleSettings) -> SeoModuleSettings {
        SeoService::normalize_settings(settings)
    }

    /// Convert the native form to a patch over the latest owner settings. The
    /// form edits seven fields; everything else remains owned by its editor.
    pub fn apply_admin_defaults(
        mut snapshot: serde_json::Value,
        input: SeoModuleSettings,
    ) -> SeoResult<serde_json::Value> {
        if let Some(locale) = input.x_default_locale.as_deref()
            && !locale.is_empty()
            && rustok_api::normalize_locale_tag(locale).is_none()
        {
            return Err(SeoError::validation("invalid SEO x-default locale"));
        }
        let input = Self::normalize_settings(input);
        let object = snapshot.as_object_mut().ok_or_else(|| {
            SeoError::configuration("persisted SEO settings must be a JSON object")
        })?;

        // Old SEO writes serialized every optional field, including None as
        // JSON null. The manifest represents these as absent or defaulted.
        for key in [
            "robots_txt_custom_content",
            "crawl_delay",
            "organization_name",
            "organization_logo_url",
            "og_site_name",
            "default_og_image_url",
            "twitter_site_handle",
            "title_suffix",
        ] {
            if object.get(key).is_some_and(serde_json::Value::is_null) {
                object.remove(key);
            }
        }

        let template = |rules| -> SeoResult<serde_json::Value> {
            let mut value = serde_json::to_value(rules)
                .map_err(|_| SeoError::validation("invalid SEO template rules"))?;
            if let Some(fields) = value.as_object_mut() {
                fields.retain(|_, value| !value.is_null());
            }
            Ok(value)
        };
        let overrides = input
            .template_overrides
            .into_iter()
            .map(|(target, rules)| Ok((target, template(rules)?)))
            .collect::<SeoResult<serde_json::Map<String, serde_json::Value>>>()?;

        for (key, value) in [
            ("default_robots", serde_json::json!(input.default_robots)),
            ("sitemap_enabled", serde_json::json!(input.sitemap_enabled)),
            (
                "allowed_redirect_hosts",
                serde_json::json!(input.allowed_redirect_hosts),
            ),
            (
                "allowed_canonical_hosts",
                serde_json::json!(input.allowed_canonical_hosts),
            ),
            (
                "x_default_locale",
                serde_json::json!(input.x_default_locale.unwrap_or_default()),
            ),
            ("template_defaults", template(input.template_defaults)?),
            ("template_overrides", serde_json::Value::Object(overrides)),
        ] {
            object.insert(key.to_string(), value);
        }
        // Preserve the size budget of the native tenant defaults form when
        // using the schema-based writer instead of the retired raw writer.
        const MAX_ADMIN_DEFAULTS_BYTES: usize = 16 * 1024;
        if serde_json::to_vec(&snapshot)
            .map_err(|_| SeoError::validation("invalid SEO settings document"))?
            .len()
            > MAX_ADMIN_DEFAULTS_BYTES
        {
            return Err(SeoError::validation(
                "SEO settings exceed the 16 KiB save limit",
            ));
        }
        Self::decode_settings(snapshot.clone())?;
        Ok(snapshot)
    }

    /// Decode and validate the SEO-owned semantics of a static settings document.
    pub fn decode_settings(value: serde_json::Value) -> SeoResult<SeoModuleSettings> {
        super::parse_persisted_settings(value).map(Self::normalize_settings)
    }
}

#[derive(Clone)]
pub struct SeoMetadataService {
    runtime: SeoService,
}

impl SeoMetadataService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    pub async fn seo_meta(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: Option<&str>,
    ) -> SeoResult<Option<SeoMetaRecord>> {
        self.runtime
            .seo_meta(tenant, target_kind, target_id, locale)
            .await
    }

    pub async fn upsert_meta(
        &self,
        tenant: &TenantContext,
        input: SeoMetaInput,
    ) -> SeoResult<SeoMetaRecord> {
        self.runtime.upsert_meta(tenant, input).await
    }

    pub async fn generate_seo_metadata(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> SeoResult<GeneratedSeoMetadata> {
        self.runtime
            .generate_seo_metadata(tenant, target_kind, target_id, locale, channel_slug)
            .await
    }

    /// Persists an AI smart-fill through the generation repository, which owns
    /// explicit-state preservation (robots/canonical/schema/og:image are never
    /// materialized from generation snapshots). Transports stay thin: they only
    /// authorize and forward.
    pub async fn ai_smart_fill_meta(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> SeoResult<SeoMetaRecord> {
        self.runtime
            .ai_smart_fill_meta(tenant, target_kind, target_id, locale, channel_slug)
            .await
    }

    #[tracing::instrument(skip(self, tenant), fields(tenant_id = %tenant.id, %target_kind, %target_id))]
    pub async fn publish_revision(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        note: Option<String>,
    ) -> SeoResult<SeoRevisionRecord> {
        self.runtime
            .publish_revision(tenant, target_kind, target_id, note)
            .await
    }

    pub async fn rollback_revision(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        revision: i32,
    ) -> SeoResult<SeoMetaRecord> {
        self.runtime
            .rollback_revision(tenant, target_kind, target_id, revision)
            .await
    }
}

#[derive(Clone)]
pub struct SeoRoutingService {
    runtime: SeoService,
}

impl SeoRoutingService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    /// Compose the SEO read surface without a transactional publisher.
    pub fn from_runtime_extensions(
        db: DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> SeoResult<Self> {
        SeoService::from_runtime_extensions(db, TransactionalEventBus::read_only(), extensions)
            .map(Self::new)
    }

    pub async fn resolve_page_context(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
    ) -> SeoResult<Option<SeoPageContext>> {
        self.runtime
            .resolve_page_context(tenant, locale, route)
            .await
    }

    pub async fn resolve_page_context_for_request(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        request: Option<&rustok_api::RequestContext>,
        admission: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> SeoResult<Option<SeoPageContext>> {
        self.runtime
            .resolve_page_context_for_request(tenant, locale, route, request, admission)
            .await
    }

    pub fn target_registry_entries(
        &self,
        capability: Option<SeoTargetCapabilityKind>,
    ) -> Vec<SeoTargetRegistryEntry> {
        self.runtime.target_registry_entries(capability)
    }

    pub async fn cross_link_suggestions(
        &self,
        tenant: &TenantContext,
        locale: Option<&str>,
        per_target_limit: Option<usize>,
    ) -> SeoResult<Vec<SeoCrossLinkSuggestionRecord>> {
        self.runtime
            .cross_link_suggestions(tenant, locale, per_target_limit)
            .await
    }
}

#[derive(Clone)]
pub struct SeoRedirectService {
    runtime: SeoService,
}

impl SeoRedirectService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    pub async fn list_redirects(&self, tenant_id: Uuid) -> SeoResult<Vec<SeoRedirectRecord>> {
        self.runtime.list_redirects(tenant_id).await
    }

    pub async fn upsert_redirect(
        &self,
        tenant: &TenantContext,
        input: SeoRedirectInput,
    ) -> SeoResult<SeoRedirectRecord> {
        self.runtime.upsert_redirect(tenant, input).await
    }
}

#[derive(Clone)]
pub struct SeoSitemapService {
    runtime: SeoService,
}

impl SeoSitemapService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    pub async fn generate_sitemaps(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoSitemapStatusRecord> {
        self.runtime
            .queue_sitemap_generation_background(tenant)
            .await
    }

    #[tracing::instrument(skip(self, _authorization))]
    pub async fn execute_next_sitemap_job(
        &self,
        _authorization: &SeoWorkerAuthorization,
    ) -> SeoResult<Option<SeoSitemapJobRecord>> {
        self.runtime.execute_next_sitemap_job_background().await
    }

    pub async fn sitemap_status(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoSitemapStatusRecord> {
        self.runtime.sitemap_status(tenant).await
    }

    pub async fn list_sitemap_jobs(
        &self,
        tenant_id: Uuid,
        limit: usize,
    ) -> SeoResult<Vec<SeoSitemapJobRecord>> {
        self.runtime.list_sitemap_jobs(tenant_id, limit).await
    }

    pub async fn sitemap_job(
        &self,
        tenant_id: Uuid,
        job_id: Uuid,
    ) -> SeoResult<Option<SeoSitemapJobRecord>> {
        self.runtime.sitemap_job(tenant_id, job_id).await
    }

    pub async fn render_robots(&self, tenant: &TenantContext) -> SeoResult<String> {
        self.runtime.render_robots(tenant).await
    }

    pub async fn robots_preview(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoRobotsPreviewRecord> {
        self.runtime.robots_preview(tenant).await
    }

    pub async fn public_sitemap_index(&self, tenant: &TenantContext) -> SeoResult<Option<String>> {
        self.runtime.public_sitemap_index(tenant).await
    }

    pub async fn public_sitemap_file(
        &self,
        tenant: &TenantContext,
        path: &str,
    ) -> SeoResult<Option<String>> {
        self.runtime.public_sitemap_file(tenant, path).await
    }

    pub async fn latest_sitemap_index(
        &self,
        tenant_id: Uuid,
    ) -> SeoResult<Option<seo_sitemap_file::Model>> {
        self.runtime.latest_sitemap_index(tenant_id).await
    }

    pub async fn sitemap_file(
        &self,
        tenant_id: Uuid,
        path: &str,
    ) -> SeoResult<Option<seo_sitemap_file::Model>> {
        self.runtime.sitemap_file(tenant_id, path).await
    }
}

#[derive(Clone)]
pub struct SeoBulkService {
    runtime: SeoService,
}

impl SeoBulkService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    async fn ensure_bulk_editor_enabled(&self, tenant_id: Uuid) -> SeoResult<()> {
        if !self
            .runtime
            .load_settings(tenant_id)
            .await?
            .submodule_bulk_editor_enabled
        {
            return Err(SeoError::configuration(
                "SEO bulk editor submodule is disabled",
            ));
        }
        Ok(())
    }

    pub async fn list_bulk_items(
        &self,
        tenant: &TenantContext,
        input: SeoBulkListInput,
    ) -> SeoResult<SeoBulkPage> {
        self.ensure_bulk_editor_enabled(tenant.id).await?;
        self.runtime.list_bulk_items_batched(tenant, input).await
    }

    pub async fn preview_bulk_selection_count(
        &self,
        tenant: &TenantContext,
        selection: SeoBulkSelectionInput,
    ) -> SeoResult<SeoBulkSelectionPreviewRecord> {
        self.ensure_bulk_editor_enabled(tenant.id).await?;
        self.runtime
            .preview_bulk_selection_count_batched(tenant, selection)
            .await
    }

    pub async fn queue_bulk_apply(
        &self,
        tenant: &TenantContext,
        created_by: Option<Uuid>,
        input: SeoBulkApplyInput,
    ) -> SeoResult<SeoBulkJobRecord> {
        self.ensure_bulk_editor_enabled(tenant.id).await?;
        self.runtime
            .queue_bulk_apply_batched(tenant, created_by, input)
            .await
    }

    pub async fn queue_bulk_export(
        &self,
        tenant: &TenantContext,
        created_by: Option<Uuid>,
        input: SeoBulkExportInput,
    ) -> SeoResult<SeoBulkJobRecord> {
        self.ensure_bulk_editor_enabled(tenant.id).await?;
        self.runtime
            .queue_bulk_export_bounded_io(tenant, created_by, input)
            .await
    }

    pub async fn queue_bulk_import(
        &self,
        tenant: &TenantContext,
        created_by: Option<Uuid>,
        input: SeoBulkImportInput,
    ) -> SeoResult<SeoBulkJobRecord> {
        self.ensure_bulk_editor_enabled(tenant.id).await?;
        self.runtime
            .queue_bulk_import_bounded_io(tenant, created_by, input)
            .await
    }

    pub async fn list_bulk_jobs(
        &self,
        tenant_id: Uuid,
        limit: usize,
        status: Option<SeoBulkJobStatus>,
    ) -> SeoResult<Vec<SeoBulkJobRecord>> {
        self.ensure_bulk_editor_enabled(tenant_id).await?;
        self.runtime.list_bulk_jobs(tenant_id, limit, status).await
    }

    pub async fn bulk_job(
        &self,
        tenant_id: Uuid,
        job_id: Uuid,
    ) -> SeoResult<Option<SeoBulkJobRecord>> {
        self.ensure_bulk_editor_enabled(tenant_id).await?;
        self.runtime.bulk_job(tenant_id, job_id).await
    }

    pub async fn bulk_artifact(
        &self,
        tenant_id: Uuid,
        job_id: Uuid,
        artifact_id: Uuid,
    ) -> SeoResult<Option<seo_bulk_job_artifact::Model>> {
        self.ensure_bulk_editor_enabled(tenant_id).await?;
        self.runtime
            .bulk_artifact(tenant_id, job_id, artifact_id)
            .await
    }

    #[tracing::instrument(skip(self, _authorization))]
    pub async fn execute_next_bulk_job(
        &self,
        _authorization: &SeoWorkerAuthorization,
    ) -> SeoResult<Option<SeoBulkJobRecord>> {
        self.runtime
            .execute_next_bulk_job_only_with_bounded_io()
            .await
    }

    #[tracing::instrument(skip(self, _authorization))]
    pub async fn execute_next_sitemap_job(
        &self,
        _authorization: &SeoWorkerAuthorization,
    ) -> SeoResult<Option<SeoSitemapJobRecord>> {
        self.runtime.execute_next_sitemap_job_background().await
    }

    #[tracing::instrument(skip(self, _authorization))]
    pub async fn execute_next_index_repair_job(
        &self,
        _authorization: &SeoWorkerAuthorization,
    ) -> SeoResult<Option<SeoIndexRepairReplayResultRecord>> {
        self.runtime
            .execute_next_index_repair_replay_job_background()
            .await
    }
}

#[derive(Clone)]
pub struct SeoOperationsService {
    runtime: SeoService,
}

impl SeoOperationsService {
    fn new(runtime: SeoService) -> Self {
        Self { runtime }
    }

    pub async fn diagnostics_summary(
        &self,
        tenant: &TenantContext,
        locale: Option<&str>,
    ) -> SeoResult<SeoDiagnosticsSummaryRecord> {
        self.runtime.diagnostics_summary(tenant, locale).await
    }

    pub async fn index_delivery_status(
        &self,
        tenant_id: Uuid,
        target_type: Option<&str>,
    ) -> SeoResult<SeoIndexDeliveryStatusRecord> {
        self.runtime
            .index_delivery_status(tenant_id, target_type)
            .await
    }

    pub async fn run_index_repair_replay(
        &self,
        tenant_id: Uuid,
        target_type: Option<&str>,
        limit: usize,
        replay_historical: bool,
    ) -> SeoResult<SeoIndexRepairReplayResultRecord> {
        self.runtime
            .queue_index_repair_replay_background(tenant_id, target_type, limit, replay_historical)
            .await
    }

    #[tracing::instrument(skip(self, _authorization))]
    pub async fn execute_next_index_repair_replay_job(
        &self,
        _authorization: &SeoWorkerAuthorization,
    ) -> SeoResult<Option<SeoIndexRepairReplayResultRecord>> {
        self.runtime
            .execute_next_index_repair_replay_job_background()
            .await
    }
}
