use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, build_locale_candidates};
use rustok_page_builder_ports::landing_artifact::{
    ComponentRegistryManifest, LandingSectionSnapshot, PageHead, StaticLandingArtifact,
    StaticLandingBuildIdentity, StaticLandingPage,
};
use rustok_page_builder_ports::materialization::{
    PageBuilderMaterializedStaticLandingArtifact, PageBuilderStaticLandingMaterializationIdentity,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, QueryFilter, QuerySelect, TransactionTrait,
    sea_query::OnConflict,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::PagesCacheReadRuntime;
use crate::entities::{
    page, page_body, page_channel_visibility, page_published_landing_artifact,
    page_static_landing_artifact,
};
use crate::error::{PagesError, PagesResult};

const MAX_DOCUMENT_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_BODY_HTML_BYTES: usize = 1536 * 1024;
const MAX_CSS_BYTES: usize = 512 * 1024;
pub(crate) const CANONICAL_ARTIFACT_INSTANCE_KEY: &str = "canonical";
const REBUILD_ARTIFACT_INSTANCE_PREFIX: &str = "rebuild:";

#[derive(Debug, Clone)]
pub(crate) struct CompiledLandingArtifact {
    pub locale: String,
    pub artifact: StaticLandingArtifact,
    pub page: StaticLandingPage,
    pub materialization_hash: String,
    pub materialization_identity: Value,
    pub runtime_snapshots: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedLandingArtifact {
    pub page_id: Uuid,
    pub locale: String,
    pub build_hash: String,
    pub artifact_hash: String,
    pub materialization_hash: Option<String>,
    pub document_html: String,
    pub body_html: String,
    pub css: String,
    pub content_hash: String,
}

/// Publication facts used by SEO, sampled under one page visibility decision.
pub(crate) struct SeoLandingProjection {
    pub(crate) primary: Option<PublishedLandingArtifact>,
    pub(crate) bound_locales: HashSet<String>,
}

#[derive(Clone)]
pub struct PageBuilderArtifactService {
    db: DatabaseConnection,
    cache: Option<PagesCacheReadRuntime>,
    publication_locales: Option<crate::PagePublicationLocales>,
}

impl PageBuilderArtifactService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            cache: None,
            publication_locales: None,
        }
    }

    pub fn with_cache(mut self, cache: Option<PagesCacheReadRuntime>) -> Self {
        self.cache = cache;
        self
    }

    /// Use the already-verified request policy for binding selection. This
    /// never changes a stored artifact or its integrity validation.
    pub fn with_publication_locales(
        mut self,
        locales: Option<&crate::PagePublicationLocales>,
    ) -> Self {
        self.publication_locales = locales.cloned();
        self
    }

    pub(crate) async fn stage_compiled_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        compiled: &CompiledLandingArtifact,
    ) -> PagesResult<Uuid> {
        compiled_materialization(compiled)?
            .verify_integrity()
            .map_err(artifact_integrity_error)?;
        enforce_size_limits(&compiled.page)?;
        let identity = &compiled.artifact.identity;
        if let Some(existing) = find_canonical_artifact_in_tx(
            txn,
            tenant_id,
            page_id,
            &compiled.locale,
            &identity.build_hash,
            &compiled.materialization_hash,
        )
        .await?
        {
            verify_record(&existing)?;
            ensure_same_artifact(&existing, compiled)?;
            return Ok(existing.id);
        }

        let artifact_id = Uuid::new_v4();
        page_static_landing_artifact::Entity::insert(artifact_model(
            artifact_id,
            tenant_id,
            page_id,
            compiled,
            CANONICAL_ARTIFACT_INSTANCE_KEY,
        )?)
        .on_conflict(
            OnConflict::columns([
                page_static_landing_artifact::Column::TenantId,
                page_static_landing_artifact::Column::PageId,
                page_static_landing_artifact::Column::Locale,
                page_static_landing_artifact::Column::BuildHash,
                page_static_landing_artifact::Column::MaterializationHash,
                page_static_landing_artifact::Column::InstanceKey,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        let stored = find_canonical_artifact_in_tx(
            txn,
            tenant_id,
            page_id,
            &compiled.locale,
            &identity.build_hash,
            &compiled.materialization_hash,
        )
        .await?
        .ok_or_else(|| {
            PagesError::artifact_integrity(
                "static landing artifact insert completed without a readable record",
            )
        })?;
        verify_record(&stored)?;
        ensure_same_artifact(&stored, compiled)?;
        Ok(stored.id)
    }

    pub(crate) async fn append_rebuilt_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        compiled: &CompiledLandingArtifact,
        rebuild_operation_id: Uuid,
    ) -> PagesResult<(Uuid, String)> {
        compiled_materialization(compiled)?
            .verify_integrity()
            .map_err(artifact_integrity_error)?;
        enforce_size_limits(&compiled.page)?;
        if rebuild_operation_id.is_nil() {
            return Err(PagesError::validation(
                "artifact rebuild operation id must not be nil",
            ));
        }
        let instance_key = rebuild_artifact_instance_key(rebuild_operation_id);
        validate_instance_key(&instance_key)?;
        let artifact_id = Uuid::new_v4();
        page_static_landing_artifact::Entity::insert(artifact_model(
            artifact_id,
            tenant_id,
            page_id,
            compiled,
            &instance_key,
        )?)
        .exec_without_returning(txn)
        .await?;

        let stored = page_static_landing_artifact::Entity::find_by_id(artifact_id)
            .filter(page_static_landing_artifact::Column::TenantId.eq(tenant_id))
            .filter(page_static_landing_artifact::Column::PageId.eq(page_id))
            .one(txn)
            .await?
            .ok_or_else(|| {
                PagesError::artifact_integrity(
                    "rebuilt static landing artifact insert completed without a readable record",
                )
            })?;
        verify_record(&stored)?;
        ensure_same_artifact(&stored, compiled)?;
        if stored.instance_key != instance_key {
            return Err(PagesError::artifact_integrity(
                "rebuilt static landing artifact instance identity drifted",
            ));
        }
        Ok((stored.id, instance_key))
    }

    pub(crate) async fn bind_existing_body_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        artifact_id: Uuid,
    ) -> PagesResult<()> {
        let body = page_body::Entity::find()
            .filter(page_body::Column::TenantId.eq(tenant_id))
            .filter(page_body::Column::PageId.eq(page_id))
            .filter(page_body::Column::Locale.eq(locale))
            .one(txn)
            .await?
            .ok_or_else(|| {
                PagesError::artifact_integrity(format!(
                    "cannot bind landing artifact: page body `{page_id}/{locale}` does not exist"
                ))
            })?;
        let artifact = page_static_landing_artifact::Entity::find_by_id(artifact_id)
            .filter(page_static_landing_artifact::Column::TenantId.eq(tenant_id))
            .filter(page_static_landing_artifact::Column::PageId.eq(page_id))
            .filter(page_static_landing_artifact::Column::Locale.eq(locale))
            .one(txn)
            .await?
            .ok_or_else(|| {
                PagesError::artifact_integrity(format!(
                    "cannot bind unknown landing artifact `{artifact_id}` to `{page_id}/{locale}`"
                ))
            })?;
        verify_record(&artifact)?;

        let now: sea_orm::prelude::DateTimeWithTimeZone = Utc::now().into();
        match page_published_landing_artifact::Entity::find_by_id(body.id)
            .one(txn)
            .await?
        {
            Some(existing) => {
                let mut active: page_published_landing_artifact::ActiveModel = existing.into();
                active.tenant_id = Set(tenant_id);
                active.page_id = Set(page_id);
                active.locale = Set(locale.to_string());
                active.artifact_id = Set(artifact_id);
                active.published_at = Set(now);
                active.update(txn).await?;
            }
            None => {
                page_published_landing_artifact::ActiveModel {
                    page_body_id: Set(body.id),
                    tenant_id: Set(tenant_id),
                    page_id: Set(page_id),
                    locale: Set(locale.to_string()),
                    artifact_id: Set(artifact_id),
                    published_at: Set(now),
                }
                .insert(txn)
                .await?;
            }
        }
        Ok(())
    }

    /// Loads the currently published artifact for a public storefront request.
    ///
    /// Page status, channel visibility, locale binding and artifact integrity are evaluated in one
    /// transaction. This prevents an unpublish or visibility update from completing between the
    /// authorization decision and the returned HTML snapshot.
    pub async fn load_public_bound_artifact_with_fallback(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        let txn = self.db.begin().await?;
        let resolved = self
            .load_public_bound_artifact_in_tx(
                &txn,
                tenant_id,
                page_id,
                locale,
                fallback_locale,
                channel_slug,
            )
            .await?;
        txn.commit().await?;
        Ok(resolved)
    }

    /// Allow a Pages-owned public projection to read associated metadata
    /// under the same page visibility lock as the published artifact.
    pub(super) async fn load_public_bound_artifact_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        let binding = resolve_public_binding_in_tx(
            txn,
            tenant_id,
            page_id,
            locale,
            fallback_locale,
            channel_slug,
            self.publication_locales.as_ref(),
        )
        .await?;
        match binding {
            Some(binding) => self
                .load_public_artifact_in_tx(txn, &binding)
                .await
                .map(Some),
            None => Ok(None),
        }
    }

    /// Whether a public storefront request has a published landing to render.
    ///
    /// The answer follows the same page status, channel visibility and locale candidates as
    /// `load_public_bound_artifact_with_fallback`, but reads only the binding, not the artifact.
    /// A storefront route uses it to answer "not found" for a page it has nothing to render for;
    /// artifact integrity is still checked by the load that renders the page.
    pub async fn has_public_bound_artifact_with_fallback(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> PagesResult<bool> {
        let txn = self.db.begin().await?;
        let bound = resolve_public_binding_in_tx(
            &txn,
            tenant_id,
            page_id,
            locale,
            fallback_locale,
            channel_slug,
            self.publication_locales.as_ref(),
        )
        .await?
        .is_some();
        txn.commit().await?;
        Ok(bound)
    }

    /// Keep a route's existing fallback order for the primary artifact. Report
    /// exact bindings separately so a fallback is never an alternate language.
    pub(crate) async fn load_seo_route_landing(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        fallback_locale: &str,
        channel_slug: Option<&str>,
        translated_locales: &[String],
    ) -> PagesResult<Option<SeoLandingProjection>> {
        let txn = self.db.begin().await?;
        let projection = if let Some(mut preferred_locales) =
            public_landing_locale_candidates_in_tx(
                &txn,
                tenant_id,
                page_id,
                locale,
                Some(fallback_locale),
                channel_slug,
                self.publication_locales.as_ref(),
            )
            .await?
        {
            if self.publication_locales.is_some() {
                preferred_locales.retain(|candidate| candidate == locale);
            }
            Some(
                self.load_seo_bindings_in_tx(
                    &txn,
                    tenant_id,
                    page_id,
                    &preferred_locales,
                    translated_locales,
                )
                .await?,
            )
        } else {
            None
        };
        txn.commit().await?;
        Ok(projection)
    }

    /// Return the primary sitemap landing and the exact locales with public
    /// bindings from the same transaction. Unlike normal route lookup, a
    /// sitemap can consider any actual translation, not just request fallbacks.
    pub(crate) async fn load_sitemap_bound_artifact(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        default_locale: &str,
        translated_locales: &[String],
    ) -> PagesResult<Option<(PublishedLandingArtifact, HashSet<String>)>> {
        let txn = self.db.begin().await?;
        let Some(preferred_locales) = public_landing_locale_candidates_in_tx(
            &txn,
            tenant_id,
            page_id,
            default_locale,
            None,
            None,
            self.publication_locales.as_ref(),
        )
        .await?
        else {
            txn.commit().await?;
            return Ok(None);
        };
        let mut primary_order: Vec<_> = preferred_locales
            .into_iter()
            .filter(|locale| translated_locales.contains(locale))
            .collect();
        primary_order.extend_from_slice(translated_locales);
        let projection = self
            .load_seo_bindings_in_tx(&txn, tenant_id, page_id, &primary_order, translated_locales)
            .await?;
        txn.commit().await?;
        Ok(projection
            .primary
            .map(|artifact| (artifact, projection.bound_locales)))
    }

    async fn load_seo_bindings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        page_id: Uuid,
        primary_order: &[String],
        translated_locales: &[String],
    ) -> PagesResult<SeoLandingProjection> {
        let translated_locales: Vec<_> = translated_locales
            .iter()
            .filter(|tag| {
                self.publication_locales
                    .as_ref()
                    .is_none_or(|policy| policy.admits(tag))
            })
            .cloned()
            .collect();
        let mut locales = translated_locales.clone();
        locales.extend_from_slice(primary_order);
        locales.sort_unstable();
        locales.dedup();
        let bindings = find_landing_bindings_batch_in_tx(txn, tenant_id, page_id, &locales).await?;
        let primary = match primary_order.iter().find_map(|locale| bindings.get(locale)) {
            Some(binding) => Some(self.load_public_artifact_in_tx(txn, binding).await?),
            None => None,
        };
        let bound_locales = translated_locales
            .iter()
            .filter(|locale| bindings.contains_key(*locale))
            .cloned()
            .collect();
        Ok(SeoLandingProjection {
            primary,
            bound_locales,
        })
    }

    async fn load_public_artifact_in_tx(
        &self,
        txn: &DatabaseTransaction,
        binding: &page_published_landing_artifact::Model,
    ) -> PagesResult<PublishedLandingArtifact> {
        let page_published_landing_artifact::Model {
            tenant_id,
            page_id,
            artifact_id,
            locale,
            ..
        } = binding;
        // Artifact rows are immutable. Repair and publication switch the owner binding to
        // another artifact ID. Only the bytes for this already-authorized binding are cached.
        let key =
            format!("pages:published-artifact:v1:{tenant_id}:{page_id}:{artifact_id}:{locale}");
        if let Some(cache) = &self.cache {
            match cache.get_json::<PublishedLandingArtifact>(&key).await {
                Ok(Some(artifact))
                    if artifact.page_id == *page_id && artifact.locale == *locale =>
                {
                    return Ok(artifact);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, %artifact_id, "Could not read cached Pages artifact")
                }
            }
        }

        let artifact = load_bound_artifact_in_tx(txn, binding).await?;
        if let Some(cache) = &self.cache
            && let Err(error) = cache.put_json(key, &artifact).await
        {
            tracing::warn!(%error, %artifact_id, "Could not cache Pages artifact");
        }
        Ok(artifact)
    }
}

async fn resolve_public_binding_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    locale: &str,
    fallback_locale: Option<&str>,
    channel_slug: Option<&str>,
    publication: Option<&crate::PagePublicationLocales>,
) -> PagesResult<Option<page_published_landing_artifact::Model>> {
    let Some(candidates) = public_landing_locale_candidates_in_tx(
        txn,
        tenant_id,
        page_id,
        locale,
        fallback_locale,
        channel_slug,
        publication,
    )
    .await?
    else {
        return Ok(None);
    };
    let mut bindings =
        find_landing_bindings_batch_in_tx(txn, tenant_id, page_id, &candidates).await?;
    Ok(candidates
        .iter()
        .find_map(|candidate| bindings.remove(candidate)))
}

/// Locales to try for a public landing read, in order, or `None` when the page is not published
/// or not visible on the request channel. The page row is read under a shared lock so that an
/// unpublish cannot complete between this decision and the read that follows in the transaction.
async fn public_landing_locale_candidates_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    locale: &str,
    fallback_locale: Option<&str>,
    channel_slug: Option<&str>,
    publication: Option<&crate::PagePublicationLocales>,
) -> PagesResult<Option<Vec<String>>> {
    if let Some(policy) = publication {
        policy.verify_scope(tenant_id, channel_slug)?;
    }
    let page_query =
        || page::Entity::find_by_id(page_id).filter(page::Column::TenantId.eq(tenant_id));
    let page = match txn.get_database_backend() {
        DbBackend::Sqlite => page_query().one(txn).await?,
        DbBackend::Postgres | DbBackend::MySql => page_query().lock_shared().one(txn).await?,
        backend => {
            return Err(PagesError::validation(format!(
                "unsupported SeaORM database backend: {:?}",
                backend
            )));
        }
    };

    let is_published = page.is_some_and(|page| page.status == "published");
    if !is_published
        || !page_is_visible_for_channel_in_tx(txn, tenant_id, page_id, channel_slug).await?
    {
        return Ok(None);
    }
    if let Some(policy) = publication {
        return Ok(Some(policy.candidates(locale)));
    }
    Ok(Some(build_locale_candidates(
        [
            Some(locale),
            fallback_locale,
            Some(PLATFORM_FALLBACK_LOCALE),
        ],
        true,
    )))
}

fn artifact_model(
    artifact_id: Uuid,
    tenant_id: Uuid,
    page_id: Uuid,
    compiled: &CompiledLandingArtifact,
    instance_key: &str,
) -> PagesResult<page_static_landing_artifact::ActiveModel> {
    validate_instance_key(instance_key)?;
    let identity = &compiled.artifact.identity;
    Ok(page_static_landing_artifact::ActiveModel {
        id: Set(artifact_id),
        tenant_id: Set(tenant_id),
        page_id: Set(page_id),
        locale: Set(compiled.locale.clone()),
        source_hash: Set(identity.source_hash.clone()),
        build_hash: Set(identity.build_hash.clone()),
        artifact_hash: Set(compiled.artifact.artifact_hash.clone()),
        materialization_hash: Set(Some(compiled.materialization_hash.clone())),
        materialization_identity: Set(Some(compiled.materialization_identity.clone())),
        runtime_snapshots: Set(Some(compiled.runtime_snapshots.clone())),
        renderer_id: Set(identity.renderer.id.clone()),
        renderer_release: Set(identity.renderer.release.clone()),
        identity: Set(to_json(identity, "landing build identity")?),
        registry: Set(to_json(&compiled.artifact.registry, "component registry")?),
        page_index: Set(i32::try_from(compiled.page.page_index)
            .map_err(|_| PagesError::validation("static landing page index exceeds i32"))?),
        fly_page_id: Set(compiled.page.page_id.clone()),
        slug: Set(compiled.page.slug.clone()),
        head: Set(to_json(&compiled.page.head, "page head")?),
        document_html: Set(compiled.page.document_html.clone()),
        body_html: Set(compiled.page.body_html.clone()),
        css: Set(compiled.page.css.clone()),
        content_hash: Set(compiled.page.content_hash.clone()),
        landing_sections: Set(to_json(
            &compiled.page.landing_sections,
            "landing section manifest",
        )?),
        instance_key: Set(instance_key.to_string()),
        created_at: Set(Utc::now().into()),
    })
}

async fn page_is_visible_for_channel_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    channel_slug: Option<&str>,
) -> PagesResult<bool> {
    let channel_slugs = page_channel_visibility::Entity::find()
        .filter(page_channel_visibility::Column::TenantId.eq(tenant_id))
        .filter(page_channel_visibility::Column::PageId.eq(page_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|record| record.channel_slug)
        .collect::<Vec<_>>();
    Ok(is_visible_for_channel(&channel_slugs, channel_slug))
}

fn is_visible_for_channel(channel_slugs: &[String], channel_slug: Option<&str>) -> bool {
    if channel_slugs.is_empty() {
        return true;
    }
    let Some(channel_slug) = channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(str::to_ascii_lowercase)
    else {
        return false;
    };
    channel_slugs.iter().any(|allowed| allowed == &channel_slug)
}

async fn find_landing_bindings_batch_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    locales: &[String],
) -> PagesResult<HashMap<String, page_published_landing_artifact::Model>> {
    if locales.is_empty() {
        return Ok(HashMap::new());
    }
    let bodies = page_body::Entity::find()
        .filter(page_body::Column::TenantId.eq(tenant_id))
        .filter(page_body::Column::PageId.eq(page_id))
        .filter(page_body::Column::Locale.is_in(locales.iter().cloned()))
        .filter(
            page_body::Column::Format
                .eq(rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT),
        )
        .select_only()
        .columns([page_body::Column::Id, page_body::Column::Locale])
        .into_tuple::<(Uuid, String)>()
        .all(txn)
        .await?;
    if bodies.is_empty() {
        return Ok(HashMap::new());
    }
    let bodies: HashMap<Uuid, String> = bodies.into_iter().collect();
    let bindings = page_published_landing_artifact::Entity::find()
        .filter(page_published_landing_artifact::Column::PageBodyId.is_in(bodies.keys().copied()))
        .filter(page_published_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_published_landing_artifact::Column::PageId.eq(page_id))
        .filter(page_published_landing_artifact::Column::Locale.is_in(locales.iter().cloned()))
        .all(txn)
        .await?;
    let mut map = HashMap::new();
    for binding in bindings {
        if bodies.get(&binding.page_body_id) == Some(&binding.locale) {
            map.insert(binding.locale.clone(), binding);
        }
    }
    Ok(map)
}

async fn load_bound_artifact_in_tx(
    txn: &DatabaseTransaction,
    binding: &page_published_landing_artifact::Model,
) -> PagesResult<PublishedLandingArtifact> {
    let record = page_static_landing_artifact::Entity::find_by_id(binding.artifact_id)
        .filter(page_static_landing_artifact::Column::TenantId.eq(binding.tenant_id))
        .filter(page_static_landing_artifact::Column::PageId.eq(binding.page_id))
        .filter(page_static_landing_artifact::Column::Locale.eq(&binding.locale))
        .one(txn)
        .await?
        .ok_or_else(|| {
            PagesError::artifact_integrity(format!(
                "published landing binding for body `{}` references an invalid artifact",
                binding.page_body_id
            ))
        })?;
    published_record(record)
}

async fn find_canonical_artifact_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    locale: &str,
    build_hash: &str,
    materialization_hash: &str,
) -> PagesResult<Option<page_static_landing_artifact::Model>> {
    Ok(page_static_landing_artifact::Entity::find()
        .filter(page_static_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_static_landing_artifact::Column::PageId.eq(page_id))
        .filter(page_static_landing_artifact::Column::Locale.eq(locale))
        .filter(page_static_landing_artifact::Column::BuildHash.eq(build_hash))
        .filter(page_static_landing_artifact::Column::MaterializationHash.eq(materialization_hash))
        .filter(
            page_static_landing_artifact::Column::InstanceKey.eq(CANONICAL_ARTIFACT_INSTANCE_KEY),
        )
        .one(txn)
        .await?)
}

fn published_record(
    record: page_static_landing_artifact::Model,
) -> PagesResult<PublishedLandingArtifact> {
    verify_record(&record)?;
    Ok(PublishedLandingArtifact {
        page_id: record.page_id,
        locale: record.locale,
        build_hash: record.build_hash,
        artifact_hash: record.artifact_hash,
        materialization_hash: record.materialization_hash,
        document_html: record.document_html,
        body_html: record.body_html,
        css: record.css,
        content_hash: record.content_hash,
    })
}

fn verify_record(record: &page_static_landing_artifact::Model) -> PagesResult<()> {
    validate_instance_key(&record.instance_key)?;
    let identity: StaticLandingBuildIdentity =
        from_json(&record.identity, "landing build identity")?;
    let registry: ComponentRegistryManifest = from_json(&record.registry, "component registry")?;
    let head: PageHead = from_json(&record.head, "page head")?;
    let landing_sections: Vec<LandingSectionSnapshot> =
        from_json(&record.landing_sections, "landing section manifest")?;
    let page_index = usize::try_from(record.page_index)
        .map_err(|_| PagesError::artifact_integrity("stored landing page index is negative"))?;
    let artifact = StaticLandingArtifact {
        identity,
        artifact_hash: record.artifact_hash.clone(),
        registry,
        pages: vec![StaticLandingPage {
            page_index,
            page_id: record.fly_page_id.clone(),
            slug: record.slug.clone(),
            head,
            document_html: record.document_html.clone(),
            body_html: record.body_html.clone(),
            css: record.css.clone(),
            content_hash: record.content_hash.clone(),
            landing_sections,
        }],
    };
    artifact
        .verify_integrity()
        .map_err(artifact_integrity_error)?;
    if record.source_hash != artifact.identity.source_hash
        || record.build_hash != artifact.identity.build_hash
        || record.renderer_id != artifact.identity.renderer.id
        || record.renderer_release != artifact.identity.renderer.release
    {
        return Err(PagesError::artifact_integrity(
            "stored static landing artifact metadata does not match its payload",
        ));
    }

    match (
        record.materialization_hash.as_ref(),
        record.materialization_identity.as_ref(),
        record.runtime_snapshots.as_ref(),
    ) {
        (None, None, None) => Ok(()),
        (Some(materialization_hash), Some(materialization_identity), Some(runtime_snapshots)) => {
            let identity: PageBuilderStaticLandingMaterializationIdentity = from_json(
                materialization_identity,
                "Page Builder landing materialization identity",
            )?;
            let runtime_snapshots =
                from_json(runtime_snapshots, "Page Builder landing runtime snapshots")?;
            let materialized = PageBuilderMaterializedStaticLandingArtifact {
                identity,
                runtime_snapshots,
                artifact,
            };
            materialized
                .verify_integrity()
                .map_err(artifact_integrity_error)?;
            if materialization_hash != &materialized.identity.materialization_hash {
                return Err(PagesError::artifact_integrity(
                    "stored landing materialization hash does not match its identity",
                ));
            }
            Ok(())
        }
        _ => Err(PagesError::artifact_integrity(
            "stored landing materialization evidence is partial",
        )),
    }
}

fn compiled_materialization(
    compiled: &CompiledLandingArtifact,
) -> PagesResult<PageBuilderMaterializedStaticLandingArtifact> {
    let identity: PageBuilderStaticLandingMaterializationIdentity = from_json(
        &compiled.materialization_identity,
        "Page Builder landing materialization identity",
    )?;
    let runtime_snapshots = from_json(
        &compiled.runtime_snapshots,
        "Page Builder landing runtime snapshots",
    )?;
    Ok(PageBuilderMaterializedStaticLandingArtifact {
        identity,
        runtime_snapshots,
        artifact: compiled.artifact.clone(),
    })
}

fn ensure_same_artifact(
    record: &page_static_landing_artifact::Model,
    compiled: &CompiledLandingArtifact,
) -> PagesResult<()> {
    if record.artifact_hash != compiled.artifact.artifact_hash
        || record.content_hash != compiled.page.content_hash
        || record.document_html != compiled.page.document_html
        || record.body_html != compiled.page.body_html
        || record.css != compiled.page.css
        || record.materialization_hash.as_deref() != Some(compiled.materialization_hash.as_str())
        || record.materialization_identity.as_ref() != Some(&compiled.materialization_identity)
        || record.runtime_snapshots.as_ref() != Some(&compiled.runtime_snapshots)
    {
        return Err(PagesError::artifact_integrity(format!(
            "static landing artifact collision for materialization hash `{}`",
            compiled.materialization_hash
        )));
    }
    Ok(())
}

pub(crate) fn rebuild_artifact_instance_key(operation_id: Uuid) -> String {
    format!("{REBUILD_ARTIFACT_INSTANCE_PREFIX}{operation_id}")
}

fn validate_instance_key(value: &str) -> PagesResult<()> {
    if value == CANONICAL_ARTIFACT_INSTANCE_KEY {
        return Ok(());
    }
    let Some(operation_id) = value.strip_prefix(REBUILD_ARTIFACT_INSTANCE_PREFIX) else {
        return Err(PagesError::artifact_integrity(
            "stored static landing artifact has an invalid instance key",
        ));
    };
    let operation_id = Uuid::parse_str(operation_id).map_err(|_| {
        PagesError::artifact_integrity(
            "stored rebuilt static landing artifact instance key is not a UUID",
        )
    })?;
    if operation_id.is_nil() {
        return Err(PagesError::artifact_integrity(
            "stored rebuilt static landing artifact instance key is nil",
        ));
    }
    Ok(())
}

fn enforce_size_limits(page: &StaticLandingPage) -> PagesResult<()> {
    enforce_max(
        "document HTML",
        page.document_html.len(),
        MAX_DOCUMENT_HTML_BYTES,
    )?;
    enforce_max("body HTML", page.body_html.len(), MAX_BODY_HTML_BYTES)?;
    enforce_max("CSS", page.css.len(), MAX_CSS_BYTES)
}

fn enforce_max(label: &str, actual: usize, maximum: usize) -> PagesResult<()> {
    if actual > maximum {
        return Err(PagesError::validation(format!(
            "static landing {label} exceeds the {maximum}-byte limit"
        )));
    }
    Ok(())
}

fn to_json(value: &impl serde::Serialize, label: &str) -> PagesResult<Value> {
    serde_json::to_value(value).map_err(|error| {
        PagesError::artifact_integrity(format!("unable to encode {label}: {error}"))
    })
}

fn from_json<T>(value: &Value, label: &str) -> PagesResult<T>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_value(value.clone()).map_err(|error| {
        PagesError::artifact_integrity(format!("unable to decode stored {label}: {error}"))
    })
}

fn artifact_integrity_error(error: impl std::fmt::Display) -> PagesError {
    PagesError::artifact_integrity(format!(
        "Page Builder static artifact integrity error: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrestricted_artifact_is_visible_without_a_channel() {
        assert!(is_visible_for_channel(&[], None));
    }

    #[test]
    fn restricted_artifact_requires_the_matching_channel() {
        let channels = vec!["web".to_string(), "mobile".to_string()];
        assert!(is_visible_for_channel(&channels, Some(" WEB ")));
        assert!(!is_visible_for_channel(&channels, Some("partner")));
        assert!(!is_visible_for_channel(&channels, None));
    }

    #[test]
    fn size_limit_rejects_oversized_document() {
        assert!(enforce_max("document HTML", 11, 10).is_err());
        assert!(enforce_max("document HTML", 10, 10).is_ok());
    }

    #[test]
    fn rebuild_instance_key_is_bounded_and_typed() {
        let operation_id = Uuid::new_v4();
        let key = rebuild_artifact_instance_key(operation_id);
        assert!(key.len() <= 64);
        validate_instance_key(&key).expect("rebuild instance key");
        assert!(validate_instance_key("rebuild:not-a-uuid").is_err());
    }
}
