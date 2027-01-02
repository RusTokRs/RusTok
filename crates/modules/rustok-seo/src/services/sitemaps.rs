use std::collections::{HashMap, HashSet};

use rustok_core::security::{SsrfProtection, ValidationResult};
use rustok_core::{DomainEvent, simple_hash};
use rustok_seo_targets::{
    SeoTargetAlternateRoute, SeoTargetCapabilityKind, SeoTargetImageRecord, SeoTargetSitemapRequest,
};
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use url::Url;
use uuid::Uuid;

use rustok_api::TenantContext;

use crate::dto::{
    SeoModuleSettings, SeoRobotsPreviewRecord, SeoSitemapFileRecord, SeoSitemapJobRecord,
    SeoSitemapStatusRecord,
};
use crate::entities as seo_meta;
use crate::entities::{seo_event_delivery, seo_sitemap_file, seo_sitemap_job};
use crate::{SeoError, SeoResult};

#[cfg(test)]
use super::SITEMAP_CHUNK_SIZE;
use super::routing::locale_prefixed_path;
use super::{MAX_SITEMAP_URLS, SeoService, normalize_effective_locale};
pub(super) mod index_generation;
pub(super) mod submission_adapters;
pub(super) mod submission_aggregation;

use index_generation::{render_sitemap_file, render_sitemap_index};
use submission_adapters::{
    SitemapSubmissionAdapter, SitemapSubmissionRuntime, SitemapSubmitEndpoint,
};
use submission_aggregation::{
    SitemapSubmissionSummary, record_invalid_endpoint, record_submission_failure,
    record_submission_success,
};

#[allow(dead_code)]
const SITEMAP_SUBMIT_TIMEOUT_SECS: u64 = 5;
const MAX_SITEMAP_FILES_IN_RESPONSE: usize = 500;
#[allow(dead_code)]
const DELIVERY_STATUS_SENT: &str = "sent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PublicOrigin(String);

#[derive(Debug, Clone, Default)]
pub(super) struct SitemapUrlRecord {
    pub(super) url: String,
    pub(super) images: Vec<SeoTargetImageRecord>,
    pub(super) alternates: Vec<SeoTargetAlternateRoute>,
}

#[allow(dead_code)]
struct SitemapEventPublication {
    tenant_id: Uuid,
    job_id: Uuid,
    event_type: String,
    idempotency_key: String,
    event: DomainEvent,
    occurred_at: chrono::DateTime<chrono::FixedOffset>,
}

impl PublicOrigin {
    pub(super) fn resolve(tenant: &TenantContext) -> SeoResult<Self> {
        let public_url = std::env::var("RUSTOK_PUBLIC_URL").ok();
        let api_url = std::env::var("RUSTOK_API_URL").ok();
        resolve_public_origin_from_values(
            tenant.domain.as_deref(),
            public_url.as_deref(),
            api_url.as_deref(),
        )
    }

    fn parse(raw: &str, source: &str) -> SeoResult<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(SeoError::configuration(format!(
                "SEO public origin from {source} must not be empty"
            )));
        }

        let candidate = if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        let mut parsed = Url::parse(candidate.as_str()).map_err(|error| {
            SeoError::configuration(format!("invalid SEO public origin from {source}: {error}"))
        })?;

        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(SeoError::configuration(format!(
                "invalid SEO public origin from {source}: URL credentials are not allowed"
            )));
        }
        if parsed.path() != "/" {
            return Err(SeoError::configuration(format!(
                "invalid SEO public origin from {source}: URL path must be empty"
            )));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(SeoError::configuration(format!(
                "invalid SEO public origin from {source}: query and fragment are not allowed"
            )));
        }

        let host = parsed
            .host_str()
            .ok_or_else(|| {
                SeoError::configuration(format!(
                    "invalid SEO public origin from {source}: URL host is required"
                ))
            })?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if host.is_empty()
            || host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".home.arpa")
        {
            return Err(SeoError::configuration(format!(
                "invalid SEO public origin from {source}: local or internal hosts are not allowed"
            )));
        }
        parsed.set_host(Some(host.as_str())).map_err(|_| {
            SeoError::configuration(format!(
                "invalid SEO public origin from {source}: URL host could not be canonicalized"
            ))
        })?;

        match SsrfProtection::new().validate_url(parsed.as_str()) {
            ValidationResult::Valid => {}
            ValidationResult::Invalid { reason } => {
                return Err(SeoError::configuration(format!(
                    "invalid SEO public origin from {source}: {reason}"
                )));
            }
            ValidationResult::Sanitized { .. } => {
                return Err(SeoError::configuration(format!(
                    "invalid SEO public origin from {source}: unexpected validation result"
                )));
            }
        }

        Ok(Self(parsed.as_str().trim_end_matches('/').to_string()))
    }

    pub(super) fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

fn resolve_public_origin_from_values(
    tenant_domain: Option<&str>,
    public_url: Option<&str>,
    api_url: Option<&str>,
) -> SeoResult<PublicOrigin> {
    let candidate = tenant_domain
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| ("tenant domain", value))
        .or_else(|| {
            public_url
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| ("RUSTOK_PUBLIC_URL", value))
        })
        .or_else(|| {
            api_url
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| ("RUSTOK_API_URL", value))
        })
        .ok_or_else(|| {
            SeoError::configuration(
                "SEO public origin is not configured; set a tenant domain, RUSTOK_PUBLIC_URL, or RUSTOK_API_URL",
            )
        })?;

    PublicOrigin::parse(candidate.1, candidate.0)
}

#[allow(dead_code)]
impl SeoService {
    pub async fn generate_sitemaps(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoSitemapStatusRecord> {
        let settings = self.load_settings(tenant.id).await?;
        if !sitemaps_enabled(&settings) {
            return Ok(disabled_sitemap_status());
        }
        let public_origin = PublicOrigin::resolve(tenant)?;
        let started_at = chrono::Utc::now().fixed_offset();
        let urls = self
            .collect_sitemap_urls(
                SeoTargetSitemapRequest::independent(
                    rustok_api::StorageScope::from_active(tenant)
                        .map_err(|error| SeoError::validation(error.to_string()))?,
                ),
                &public_origin,
                &settings.sitemap_exclude_patterns,
            )
            .await?;
        if urls.len() > MAX_SITEMAP_URLS {
            return Err(SeoError::validation(format!(
                "sitemap URL set exceeds the {MAX_SITEMAP_URLS} URL limit"
            )));
        }
        let completed_at = chrono::Utc::now().fixed_offset();
        let completed_job = self
            .persist_generated_sitemap_in_tx(
                tenant,
                &public_origin,
                &urls,
                &settings,
                started_at,
                completed_at,
            )
            .await?;

        if !settings.sitemap_submission_endpoints.is_empty() {
            let submission_error = match self
                .submit_sitemap_endpoints(&public_origin, &settings)
                .await
            {
                Ok(()) => None,
                Err(error) => {
                    tracing::warn!(tenant_id = %tenant.id, error = %error, "SEO sitemap submission failed");
                    Some(error)
                }
            };
            self.record_sitemap_submission_outcome(
                tenant.id,
                completed_job.id,
                settings.sitemap_submission_endpoints.len() as i32,
                submission_error.map(|err| err.to_string()),
            )
            .await?;
        }

        self.sitemap_status(tenant).await
    }

    async fn persist_generated_sitemap_in_tx(
        &self,
        tenant: &TenantContext,
        public_origin: &PublicOrigin,
        urls: &[SitemapUrlRecord],
        settings: &SeoModuleSettings,
        started_at: chrono::DateTime<chrono::FixedOffset>,
        completed_at: chrono::DateTime<chrono::FixedOffset>,
    ) -> SeoResult<seo_sitemap_job::Model> {
        let txn = self.db.begin().await?;
        let file_count =
            sitemap_file_count(urls.len(), settings.sitemap_max_entries_per_file as usize) as i32;
        let job = seo_sitemap_job::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            status: Set("completed".to_string()),
            file_count: Set(file_count),
            started_at: Set(Some(started_at)),
            completed_at: Set(Some(completed_at)),
            last_error: Set(None),
            created_at: Set(started_at),
            updated_at: Set(completed_at),
        }
        .insert(&txn)
        .await?;

        self.persist_sitemap_files_in_tx(
            &txn,
            tenant,
            public_origin,
            job.id,
            urls,
            settings,
            completed_at,
        )
        .await?;

        let event_type = "seo.sitemap.generated";
        let idempotency_key = sitemap_event_key(
            event_type,
            tenant.id,
            &[job.id.to_string(), file_count.to_string()],
        );
        self.publish_sitemap_event_in_tx(
            &txn,
            SitemapEventPublication {
                tenant_id: tenant.id,
                job_id: job.id,
                event_type: event_type.to_string(),
                idempotency_key: idempotency_key.clone(),
                event: DomainEvent::SeoSitemapGenerated {
                    job_id: job.id,
                    file_count,
                    idempotency_key,
                },
                occurred_at: completed_at,
            },
        )
        .await?;

        txn.commit().await?;
        Ok(job)
    }

    async fn record_sitemap_submission_outcome(
        &self,
        tenant_id: Uuid,
        job_id: Uuid,
        endpoint_count: i32,
        error: Option<String>,
    ) -> SeoResult<()> {
        let txn = self.db.begin().await?;
        let Some(job) = seo_sitemap_job::Entity::find_by_id(job_id)
            .filter(seo_sitemap_job::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
        else {
            return Err(SeoError::NotFound);
        };

        let now = chrono::Utc::now().fixed_offset();
        let success = error.is_none();
        let mut active_job: seo_sitemap_job::ActiveModel = job.into();
        active_job.last_error = Set(error.clone());
        active_job.updated_at = Set(now);
        active_job.update(&txn).await?;

        let event_type = "seo.sitemap.submitted";
        let idempotency_key = sitemap_event_key(
            event_type,
            tenant_id,
            &[
                job_id.to_string(),
                endpoint_count.to_string(),
                success.to_string(),
            ],
        );
        self.publish_sitemap_event_in_tx(
            &txn,
            SitemapEventPublication {
                tenant_id,
                job_id,
                event_type: event_type.to_string(),
                idempotency_key: idempotency_key.clone(),
                event: DomainEvent::SeoSitemapSubmitted {
                    job_id,
                    endpoint_count,
                    success,
                    error,
                    idempotency_key,
                },
                occurred_at: now,
            },
        )
        .await?;

        txn.commit().await?;
        Ok(())
    }

    async fn publish_sitemap_event_in_tx(
        &self,
        txn: &DatabaseTransaction,
        publication: SitemapEventPublication,
    ) -> SeoResult<()> {
        let SitemapEventPublication {
            tenant_id,
            job_id,
            event_type,
            idempotency_key,
            event,
            occurred_at,
        } = publication;
        let existing = seo_event_delivery::Entity::find()
            .filter(seo_event_delivery::Column::TenantId.eq(tenant_id))
            .filter(seo_event_delivery::Column::IdempotencyKey.eq(idempotency_key.as_str()))
            .one(txn)
            .await?;
        if existing.is_some() {
            return Ok(());
        }

        let outbox_event_id = self
            .event_bus
            .publish_in_tx_with_envelope_id(txn, tenant_id, None, event)
            .await
            .map_err(|error| transactional_event_error("sitemap event", error))?;
        seo_event_delivery::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            event_type: Set(event_type),
            idempotency_key: Set(idempotency_key),
            source_kind: Set(Some("sitemap_job".to_string())),
            source_id: Set(Some(job_id)),
            status: Set(DELIVERY_STATUS_SENT.to_string()),
            outbox_event_id: Set(Some(outbox_event_id)),
            last_error: Set(None),
            created_at: Set(occurred_at),
            updated_at: Set(occurred_at),
            dispatched_at: Set(Some(occurred_at)),
        }
        .insert(txn)
        .await?;

        Ok(())
    }

    pub async fn sitemap_status(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoSitemapStatusRecord> {
        let settings = self.load_settings(tenant.id).await?;
        if !sitemaps_enabled(&settings) || !self.any_public_sitemap_owner_enabled(tenant.id).await?
        {
            return Ok(disabled_sitemap_status());
        }

        let latest_job = seo_sitemap_job::Entity::find()
            .filter(seo_sitemap_job::Column::TenantId.eq(tenant.id))
            .order_by_desc(seo_sitemap_job::Column::CreatedAt)
            .one(&self.db)
            .await?;
        let Some(latest_job) = latest_job else {
            return Ok(SeoSitemapStatusRecord {
                enabled: true,
                latest_job_id: None,
                status: None,
                file_count: 0,
                generated_at: None,
                files: Vec::new(),
            });
        };

        let files_map = self
            .load_sitemap_files_for_jobs(tenant.id, &[latest_job.id])
            .await?;

        Ok(SeoSitemapStatusRecord {
            enabled: true,
            latest_job_id: Some(latest_job.id),
            status: Some(latest_job.status),
            file_count: latest_job.file_count,
            generated_at: latest_job.completed_at.map(Into::into),
            files: files_map.get(&latest_job.id).cloned().unwrap_or_default(),
        })
    }

    pub async fn list_sitemap_jobs(
        &self,
        tenant_id: Uuid,
        limit: usize,
    ) -> SeoResult<Vec<SeoSitemapJobRecord>> {
        if tenant_id.is_nil() {
            return Err(SeoError::validation("tenant_id must not be nil"));
        }
        let bounded_limit = limit.clamp(1, 100);
        let jobs = seo_sitemap_job::Entity::find()
            .filter(seo_sitemap_job::Column::TenantId.eq(tenant_id))
            .order_by_desc(seo_sitemap_job::Column::CreatedAt)
            .limit(bounded_limit as u64)
            .all(&self.db)
            .await?;
        let jobs = jobs.into_iter().take(bounded_limit).collect::<Vec<_>>();
        let job_ids = jobs.iter().map(|job| job.id).collect::<Vec<_>>();
        let files_map = self
            .load_sitemap_files_for_jobs(tenant_id, &job_ids)
            .await?;

        Ok(jobs
            .into_iter()
            .map(|job| map_sitemap_job_record(job, &files_map))
            .collect())
    }

    pub async fn sitemap_job(
        &self,
        tenant_id: Uuid,
        job_id: Uuid,
    ) -> SeoResult<Option<SeoSitemapJobRecord>> {
        if tenant_id.is_nil() {
            return Err(SeoError::validation("tenant_id must not be nil"));
        }
        if job_id.is_nil() {
            return Err(SeoError::validation("job_id must not be nil"));
        }
        let Some(job) = seo_sitemap_job::Entity::find()
            .filter(seo_sitemap_job::Column::TenantId.eq(tenant_id))
            .filter(seo_sitemap_job::Column::Id.eq(job_id))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let files_map = self
            .load_sitemap_files_for_jobs(tenant_id, &[job.id])
            .await?;

        Ok(Some(map_sitemap_job_record(job, &files_map)))
    }

    pub async fn render_robots(&self, tenant: &TenantContext) -> SeoResult<String> {
        let settings = self.load_settings(tenant.id).await?;
        if !sitemaps_enabled(&settings) || !self.any_public_sitemap_owner_enabled(tenant.id).await?
        {
            return Ok(render_robots_body_with_settings("", &settings));
        }
        let public_origin = PublicOrigin::resolve(tenant)?;
        Ok(render_robots_body_with_settings(
            public_origin.as_str(),
            &settings,
        ))
    }

    pub async fn robots_preview(
        &self,
        tenant: &TenantContext,
    ) -> SeoResult<SeoRobotsPreviewRecord> {
        let settings = self.load_settings(tenant.id).await?;
        let public_origin = PublicOrigin::resolve(tenant)?;
        let base_url = public_origin.as_str();

        let sitemap_available =
            sitemaps_enabled(&settings) && self.any_public_sitemap_owner_enabled(tenant.id).await?;
        Ok(SeoRobotsPreviewRecord {
            body: render_robots_body_with_settings(
                if sitemap_available { base_url } else { "" },
                &settings,
            ),
            public_url: format!("{base_url}/robots.txt"),
            sitemap_index_url: sitemap_available.then(|| format!("{base_url}/sitemap.xml")),
        })
    }

    /// Whether the public sitemap surface is available for this tenant.
    ///
    /// Availability matches collection semantics: a public sitemap exists when
    /// at least one sitemap-capable owner module is enabled, and disabled
    /// owners are skipped by candidate collection instead of hiding every
    /// owner's routes. The previous all-or-nothing gate let a single disabled
    /// module 404 all public sitemap/robots entries, including routes the
    /// enabled owners still expose. Fails closed when no capable owner exists.
    pub(super) async fn any_public_sitemap_owner_enabled(
        &self,
        tenant_id: Uuid,
    ) -> SeoResult<bool> {
        for provider in self
            .registry
            .providers_with_capability(SeoTargetCapabilityKind::Sitemaps)
        {
            if self
                .owner_module_enabled(tenant_id, provider.owner_module_slug())
                .await?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Serve a public sitemap using current owner visibility when an owner can
    /// narrow it between operator jobs. A stored XML page might still contain
    /// routes since made private by a setting or an audience policy.
    pub async fn public_sitemap_index(&self, tenant: &TenantContext) -> SeoResult<Option<String>> {
        let Some(file) = self.latest_sitemap_index(tenant.id).await? else {
            return Ok(None);
        };
        if !self.public_sitemap_requires_refresh(tenant.id).await? {
            return Ok(Some(file.content));
        }
        self.render_current_public_sitemap(tenant, "sitemap.xml")
            .await
    }

    pub async fn public_sitemap_file(
        &self,
        tenant: &TenantContext,
        path: &str,
    ) -> SeoResult<Option<String>> {
        if self.public_sitemap_requires_refresh(tenant.id).await? {
            // Reject unexpected/oversized page names before collecting live
            // owner candidates; an arbitrary path must not cause a full scan.
            if path != "sitemap.xml" && live_sitemap_page_index(path).is_none() {
                return Ok(None);
            }
            // A public sitemap must still have an operator-generated job. The
            // live content is only used to enforce a changed owner policy.
            if self.latest_sitemap_index(tenant.id).await?.is_none() {
                return Ok(None);
            }
            return self.render_current_public_sitemap(tenant, path).await;
        }
        Ok(self
            .sitemap_file(tenant.id, path)
            .await?
            .map(|file| file.content))
    }

    async fn public_sitemap_requires_refresh(&self, tenant_id: Uuid) -> SeoResult<bool> {
        let mut refresh = false;
        for provider in self
            .registry
            .providers_with_capability(SeoTargetCapabilityKind::Sitemaps)
        {
            // Evaluate every provider, even after one requested refresh, so a
            // missing privacy reader cannot silently fall back to a stale file.
            if !self
                .owner_module_enabled(tenant_id, provider.owner_module_slug())
                .await?
            {
                // A disabled owner contributes no candidates to the live rebuild,
                // while a stored file may still contain its URLs: force the live
                // rebuild path (which skips it) instead of probing a module that
                // is switched off. Privacy-narrowing wins over serving the cache.
                refresh = true;
                continue;
            }
            refresh |= provider
                .public_sitemap_requires_refresh(&self.target_runtime(), tenant_id)
                .await
                .map_err(|error| {
                    SeoError::validation(format!(
                        "SEO target provider `{}` failed to validate public sitemap: {error}",
                        provider.slug().as_str()
                    ))
                })?;
        }
        Ok(refresh)
    }

    async fn render_current_public_sitemap(
        &self,
        tenant: &TenantContext,
        path: &str,
    ) -> SeoResult<Option<String>> {
        let settings = self.load_settings(tenant.id).await?;
        let origin = PublicOrigin::resolve(tenant)?;
        let urls = self
            .collect_sitemap_urls(
                SeoTargetSitemapRequest::independent(
                    rustok_api::StorageScope::from_active(tenant)
                        .map_err(|error| SeoError::validation(error.to_string()))?,
                ),
                &origin,
                &settings.sitemap_exclude_patterns,
            )
            .await?;
        if urls.len() > MAX_SITEMAP_URLS {
            return Err(SeoError::validation(format!(
                "sitemap URL set exceeds the {MAX_SITEMAP_URLS} URL limit"
            )));
        }
        Ok(render_live_public_sitemap(&urls, &origin, &settings, path))
    }

    pub async fn latest_sitemap_index(
        &self,
        tenant_id: Uuid,
    ) -> SeoResult<Option<seo_sitemap_file::Model>> {
        let settings = self.load_settings(tenant_id).await?;
        if !sitemaps_enabled(&settings) || !self.any_public_sitemap_owner_enabled(tenant_id).await?
        {
            return Ok(None);
        }
        seo_sitemap_file::Entity::find()
            .filter(seo_sitemap_file::Column::TenantId.eq(tenant_id))
            .filter(seo_sitemap_file::Column::Path.eq("sitemap.xml"))
            .order_by_desc(seo_sitemap_file::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    pub async fn sitemap_file(
        &self,
        tenant_id: Uuid,
        path: &str,
    ) -> SeoResult<Option<seo_sitemap_file::Model>> {
        let settings = self.load_settings(tenant_id).await?;
        if !sitemaps_enabled(&settings) || !self.any_public_sitemap_owner_enabled(tenant_id).await?
        {
            return Ok(None);
        }
        seo_sitemap_file::Entity::find()
            .filter(seo_sitemap_file::Column::TenantId.eq(tenant_id))
            .filter(seo_sitemap_file::Column::Path.eq(path))
            .order_by_desc(seo_sitemap_file::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    async fn load_sitemap_files_for_jobs(
        &self,
        tenant_id: Uuid,
        job_ids: &[Uuid],
    ) -> SeoResult<HashMap<Uuid, Vec<SeoSitemapFileRecord>>> {
        if job_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut map = HashMap::<Uuid, Vec<SeoSitemapFileRecord>>::new();
        for job_id in job_ids {
            let files = seo_sitemap_file::Entity::find()
                .filter(seo_sitemap_file::Column::TenantId.eq(tenant_id))
                .filter(seo_sitemap_file::Column::JobId.eq(*job_id))
                .order_by_asc(seo_sitemap_file::Column::Path)
                .limit(MAX_SITEMAP_FILES_IN_RESPONSE as u64)
                .all(&self.db)
                .await?;
            map.insert(
                *job_id,
                files
                    .into_iter()
                    .map(|file| SeoSitemapFileRecord {
                        id: file.id,
                        path: file.path,
                        url_count: file.url_count,
                        created_at: file.created_at.into(),
                    })
                    .collect(),
            );
        }

        Ok(map)
    }

    async fn persist_sitemap_files_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant: &TenantContext,
        public_origin: &PublicOrigin,
        job_id: Uuid,
        urls: &[SitemapUrlRecord],
        settings: &SeoModuleSettings,
        now: chrono::DateTime<chrono::FixedOffset>,
    ) -> SeoResult<Vec<seo_sitemap_file::Model>> {
        let chunk_size = settings.sitemap_max_entries_per_file.max(1) as usize;
        let chunks = urls.chunks(chunk_size).collect::<Vec<_>>();
        let mut files = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            files.push(
                seo_sitemap_file::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    tenant_id: Set(tenant.id),
                    job_id: Set(job_id),
                    path: Set(format!("sitemap-{}.xml", index + 1)),
                    url_count: Set(chunk.len() as i32),
                    content: Set(render_sitemap_file(
                        chunk,
                        settings.sitemap_changefreq.as_str(),
                        settings.sitemap_priority.as_str(),
                        settings.sitemap_include_images,
                        settings.hreflang_in_sitemap
                            && settings.hreflang_enabled
                            && settings.submodule_hreflang_enabled,
                    )),
                    created_at: Set(now),
                    updated_at: Set(now),
                }
                .insert(txn)
                .await?,
            );
        }

        let index_urls = files
            .iter()
            .map(|file| format!("{}/sitemaps/{}", public_origin.as_str(), file.path))
            .collect::<Vec<_>>();
        files.insert(
            0,
            seo_sitemap_file::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant.id),
                job_id: Set(job_id),
                path: Set("sitemap.xml".to_string()),
                url_count: Set(urls.len() as i32),
                content: Set(render_sitemap_index(index_urls.as_slice())),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(txn)
            .await?,
        );

        Ok(files)
    }

    pub(super) async fn collect_sitemap_urls(
        &self,
        request: SeoTargetSitemapRequest<'_>,
        public_origin: &PublicOrigin,
        exclude_patterns: &[String],
    ) -> SeoResult<Vec<SitemapUrlRecord>> {
        let tenant_id = request.tenant_id();
        let runtime = self.target_runtime();
        request
            .validate_runtime(&runtime)
            .map_err(|error| SeoError::validation(error.to_string()))?;
        let base_url = public_origin.as_str();
        let mut urls = Vec::new();
        for provider in self
            .registry
            .providers_with_capability(SeoTargetCapabilityKind::Sitemaps)
        {
            if !self
                .owner_module_enabled(tenant_id, provider.owner_module_slug())
                .await?
            {
                continue;
            }
            let candidates = provider
                .sitemap_candidates(&runtime, request)
                .await
                .map_err(|error| {
                    SeoError::validation(format!(
                        "SEO target provider `{}` failed to collect sitemap candidates: {error}",
                        provider.slug().as_str()
                    ))
                })?;
            // The shared collector is a final owner-bound proof gate: a
            // registered provider cannot return another target kind or
            // reintroduce a disabled locale through a candidate or alternate.
            if let Some(policy) = request.publication() {
                let kind = provider.slug();
                let mut identities = std::collections::HashSet::new();
                if candidates.iter().any(|candidate| {
                    candidate.target_id.is_nil()
                        || candidate.target_kind != kind
                        || !identities.insert(candidate.target_id)
                        || !policy.admits(&candidate.locale)
                        || candidate
                            .alternates
                            .iter()
                            .any(|alternate| !policy.admits(&alternate.locale))
                }) {
                    return Err(SeoError::validation(
                        "SEO sitemap provider returned an inconsistent selected candidate inventory",
                    ));
                }
            }
            let candidate_target_ids: Vec<Uuid> = candidates.iter().map(|c| c.target_id).collect();
            let noindex_ids = load_noindex_target_ids(
                &self.db,
                tenant_id,
                provider.slug().as_str(),
                candidate_target_ids.as_slice(),
            )
            .await?;
            for candidate in candidates {
                if noindex_ids.contains(&candidate.target_id) {
                    continue;
                }
                let locale = normalize_effective_locale(
                    candidate.locale.as_str(),
                    request.default_locale(),
                )?;
                let route = sitemap_locale_path(locale.as_str(), candidate.route.as_str());
                if !sitemap_route_excluded(candidate.route.as_str(), exclude_patterns)
                    && !sitemap_route_excluded(route.as_str(), exclude_patterns)
                {
                    let alternates = candidate
                        .alternates
                        .into_iter()
                        .filter_map(|alternate| {
                            let alternate_locale = match normalize_effective_locale(
                                alternate.locale.as_str(),
                                request.default_locale(),
                            ) {
                                Ok(loc) => loc,
                                Err(err) => {
                                    tracing::warn!(
                                        %err,
                                        locale = %alternate.locale,
                                        "Skipping invalid alternate locale in sitemap candidate"
                                    );
                                    return None;
                                }
                            };
                            let alternate_route = sitemap_locale_path(
                                alternate_locale.as_str(),
                                alternate.route.as_str(),
                            );
                            Some(SeoTargetAlternateRoute {
                                locale: alternate_locale,
                                route: sitemap_public_url(base_url, alternate_route.as_str()),
                            })
                        })
                        .collect();
                    let images = candidate
                        .images
                        .into_iter()
                        .filter_map(|mut image| {
                            let is_absolute = image.url.starts_with("http://")
                                || image.url.starts_with("https://");
                            let is_root_relative =
                                image.url.starts_with('/') && !image.url.starts_with("//");
                            if is_root_relative {
                                image.url = sitemap_public_url(base_url, image.url.as_str());
                            }
                            (is_absolute || is_root_relative).then_some(image)
                        })
                        .collect();
                    urls.push(SitemapUrlRecord {
                        url: sitemap_public_url(base_url, route.as_str()),
                        images,
                        alternates,
                    });
                }
            }
        }

        urls.sort_by(|left, right| left.url.cmp(&right.url));
        urls.dedup_by(|left, right| left.url == right.url);
        Ok(urls)
    }
}

impl SeoService {
    async fn submit_sitemap_endpoints(
        &self,
        public_origin: &PublicOrigin,
        settings: &crate::dto::SeoModuleSettings,
    ) -> SeoResult<()> {
        if settings.sitemap_submission_endpoints.is_empty() {
            return Ok(());
        }
        let sitemap_index_url = format!("{}/sitemap.xml", public_origin.as_str());
        let runtime = SitemapSubmissionRuntime::default_with_timeout(SITEMAP_SUBMIT_TIMEOUT_SECS)
            .map_err(|err| SeoError::validation(err.to_string()))?;
        self.submit_sitemap_endpoints_with_adapter(
            settings.sitemap_submission_endpoints.as_slice(),
            sitemap_index_url.as_str(),
            runtime.adapter(),
        )
        .await
    }

    async fn submit_sitemap_endpoints_with_adapter(
        &self,
        endpoints: &[String],
        sitemap_index_url: &str,
        adapter: &dyn SitemapSubmissionAdapter,
    ) -> SeoResult<()> {
        let summary = self
            .collect_submission_summary(endpoints, sitemap_index_url, adapter)
            .await;
        let telemetry = summary.telemetry_snapshot();
        tracing::debug!(
            success_count = summary.success_count,
            failure_count = summary.failure_count,
            endpoint_status_count = telemetry.endpoint_statuses.len(),
            endpoint_statuses = ?telemetry.endpoint_statuses,
            omitted_endpoint_status_count = telemetry.omitted_endpoint_status_count,
            "SEO sitemap endpoint submission finished"
        );
        match summary.into_error() {
            Some(message) => Err(SeoError::validation(message)),
            None => Ok(()),
        }
    }

    async fn collect_submission_summary(
        &self,
        endpoints: &[String],
        sitemap_index_url: &str,
        adapter: &dyn SitemapSubmissionAdapter,
    ) -> SitemapSubmissionSummary {
        let mut summary = SitemapSubmissionSummary::default();
        for endpoint in endpoints {
            let Some(url) = build_sitemap_submission_url(endpoint.as_str(), sitemap_index_url)
            else {
                record_invalid_endpoint(&mut summary, endpoint.as_str());
                continue;
            };
            let request = SitemapSubmitEndpoint {
                endpoint: endpoint.clone(),
                request_url: url,
            };
            match adapter.submit_sitemap_index(request).await {
                Ok(()) => record_submission_success(&mut summary, endpoint.as_str()),
                Err(error) => {
                    record_submission_failure(&mut summary, endpoint.as_str(), error.to_string());
                }
            }
        }
        summary
    }
}

fn sitemap_file_count(url_count: usize, chunk_size: usize) -> usize {
    if url_count == 0 {
        1
    } else {
        ((url_count - 1) / chunk_size.max(1)) + 2
    }
}

fn sitemap_event_key(scope: &str, tenant_id: Uuid, parts: &[String]) -> String {
    let mut payload = format!("{scope}|{tenant_id}");
    for part in parts {
        payload.push('|');
        payload.push_str(part.as_str());
    }
    format!("{scope}:{:016x}", simple_hash(payload.as_str()))
}

fn transactional_event_error(context: &str, error: rustok_core::Error) -> SeoError {
    SeoError::Database(sea_orm::DbErr::Custom(format!(
        "failed to enqueue {context} transactionally: {error}"
    )))
}

fn map_sitemap_job_record(
    job: seo_sitemap_job::Model,
    files_map: &HashMap<Uuid, Vec<SeoSitemapFileRecord>>,
) -> SeoSitemapJobRecord {
    SeoSitemapJobRecord {
        id: job.id,
        status: job.status,
        file_count: job.file_count,
        started_at: job.started_at.map(Into::into),
        completed_at: job.completed_at.map(Into::into),
        last_error: job.last_error,
        files: files_map.get(&job.id).cloned().unwrap_or_default(),
    }
}

fn disabled_sitemap_status() -> SeoSitemapStatusRecord {
    SeoSitemapStatusRecord {
        enabled: false,
        latest_job_id: None,
        status: None,
        file_count: 0,
        generated_at: None,
        files: Vec::new(),
    }
}

pub(super) fn sitemaps_enabled(settings: &SeoModuleSettings) -> bool {
    settings.sitemap_enabled && settings.submodule_sitemaps_enabled
}

pub(super) fn sitemap_locale_path(locale: &str, path: &str) -> String {
    locale_prefixed_path(locale, path)
}

pub(super) fn sitemap_public_url(public_origin: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{public_origin}{path}")
    }
}

pub(super) fn sitemap_route_excluded(route: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return false;
        }
        let Some((prefix, tail)) = pattern.split_once('*') else {
            return route == pattern;
        };
        let Some(remaining) = route.strip_prefix(prefix) else {
            return false;
        };
        let (middle, suffix) = tail.rsplit_once('*').unwrap_or(("", tail));
        // Reserve the anchored suffix before consuming interior pieces. Its
        // first occurrence is not necessarily the one at the end of the route.
        let Some(mut remaining) = remaining.strip_suffix(suffix) else {
            return false;
        };
        for segment in middle.split('*').filter(|segment| !segment.is_empty()) {
            let Some((_, rest)) = remaining.split_once(segment) else {
                return false;
            };
            remaining = rest;
        }
        true
    })
}

pub(super) async fn load_noindex_target_ids(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    target_type: &str,
    target_ids: &[Uuid],
) -> SeoResult<HashSet<Uuid>> {
    let mut noindex_ids = HashSet::new();
    for chunk in target_ids.chunks(500) {
        let models = seo_meta::Entity::find()
            .filter(seo_meta::Column::TenantId.eq(tenant_id))
            .filter(seo_meta::Column::TargetType.eq(target_type))
            .filter(seo_meta::Column::TargetId.is_in(chunk.iter().copied()))
            .filter(seo_meta::Column::NoIndex.eq(true))
            .all(db)
            .await?;
        for model in models {
            noindex_ids.insert(model.target_id);
        }
    }
    Ok(noindex_ids)
}

fn live_sitemap_page_index(path: &str) -> Option<usize> {
    let index = path
        .strip_prefix("sitemap-")?
        .strip_suffix(".xml")?
        .parse::<usize>()
        .ok()?;
    (index > 0 && index <= MAX_SITEMAP_URLS && path == format!("sitemap-{index}.xml"))
        .then_some(index)
}

fn render_live_public_sitemap(
    urls: &[SitemapUrlRecord],
    origin: &PublicOrigin,
    settings: &SeoModuleSettings,
    path: &str,
) -> Option<String> {
    let chunk_size = settings.sitemap_max_entries_per_file.max(1) as usize;
    if path == "sitemap.xml" {
        let files = (1..=urls.len().div_ceil(chunk_size))
            .map(|index| format!("{}/sitemaps/sitemap-{index}.xml", origin.as_str()))
            .collect::<Vec<_>>();
        return Some(render_sitemap_index(&files));
    }
    let index = live_sitemap_page_index(path)?;
    let start = (index - 1).checked_mul(chunk_size)?;
    let chunk = urls.get(start..urls.len().min(start.checked_add(chunk_size)?))?;
    if chunk.is_empty() {
        return None;
    }
    Some(render_sitemap_file(
        chunk,
        settings.sitemap_changefreq.as_str(),
        settings.sitemap_priority.as_str(),
        settings.sitemap_include_images,
        settings.hreflang_in_sitemap
            && settings.hreflang_enabled
            && settings.submodule_hreflang_enabled,
    ))
}

fn render_robots_body_with_settings(base_url: &str, settings: &SeoModuleSettings) -> String {
    let mut lines = vec!["User-agent: *".to_string(), "Allow: /".to_string()];
    lines.extend(
        settings
            .disallow_paths
            .iter()
            .map(|path| format!("Disallow: {path}")),
    );
    if let Some(delay) = settings.crawl_delay {
        lines.push(format!("Crawl-delay: {delay}"));
    }
    if sitemaps_enabled(settings) && !base_url.is_empty() {
        lines.push(format!("Sitemap: {base_url}/sitemap.xml"));
    }
    if let Some(custom) = settings.robots_txt_custom_content.as_deref() {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
    }
    format!("{}\n", lines.join("\n"))
}

#[cfg(test)]
fn render_robots_body(base_url: &str, sitemap_enabled: bool) -> String {
    let settings = SeoModuleSettings {
        sitemap_enabled,
        ..Default::default()
    };
    render_robots_body_with_settings(base_url, &settings)
}

fn build_sitemap_submission_url(endpoint: &str, sitemap_index_url: &str) -> Option<String> {
    let normalized = endpoint.trim();
    if normalized.is_empty() {
        return None;
    }
    if normalized.contains("{sitemap_url}") {
        let encoded: String =
            url::form_urlencoded::byte_serialize(sitemap_index_url.as_bytes()).collect();
        let replaced = normalized.replace("{sitemap_url}", encoded.as_str());
        let parsed = Url::parse(replaced.as_str()).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        return Some(parsed.to_string());
    }
    let mut parsed = Url::parse(normalized).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed
        .query_pairs()
        .any(|(name, _)| name.eq_ignore_ascii_case("sitemap"))
    {
        parsed
            .query_pairs_mut()
            .append_pair("sitemap", sitemap_index_url);
    }
    Some(parsed.to_string())
}

pub(super) fn normalize_sitemap_submission_endpoints(values: &[String]) -> Vec<String> {
    use std::collections::BTreeSet;

    let mut unique = BTreeSet::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(parsed) = url::Url::parse(trimmed) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let mut normalized = parsed;
        normalized.set_fragment(None);
        unique.insert(normalized.to_string());
    }
    unique.into_iter().collect()
}

#[cfg(test)]
mod tests;
