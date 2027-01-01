use std::collections::HashMap;

use chrono::{DateTime, SecondsFormat};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait,
    prelude::DateTimeWithTimeZone,
    sea_query::{Expr, Query},
};
use tracing::instrument;
use uuid::Uuid;

use crate::PageStatus;
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource};
use rustok_core::SecurityContext;

use crate::dto::{
    ListPagesFilter, PageBodyState, PageListItem, PageResponse, PageTranslationResponse,
};
use crate::entities::{
    page, page_body, page_body_draft, page_channel_visibility, page_translation,
};
use crate::error::{PagesError, PagesResult};
use crate::services::rbac::{can_read_non_public_pages, can_read_page_source, enforce_scope};

use super::helpers::{
    apply_public_page_channel_filter, available_locales, body_for_locale, body_for_locale_draft,
    is_page_visible_for_channel, merge_working_bodies, normalize_locale, normalize_slug,
    page_body_response, page_translation_response, resolve_translation_candidates,
    resolve_translation_record, status_to_storage, storage_to_status,
};
use super::persistence::begin_page_read_snapshot;
use super::{PageResponseParts, PageService, WorkingBody};

const MAX_PAGE_LIST_SIZE: u64 = 100;

pub(crate) fn normalize_page_list_size(requested: u64) -> u64 {
    requested.clamp(1, MAX_PAGE_LIST_SIZE)
}

#[derive(Clone, Copy)]
enum PublishedSlugVisibility<'a> {
    AnyChannel,
    PublicChannel(Option<&'a str>),
}

fn validate_page_read(
    security: &SecurityContext,
    locale: &str,
    fallback_locale: Option<&str>,
) -> PagesResult<(String, Option<String>)> {
    enforce_scope(security, Resource::Pages, Action::Read)?;
    Ok((
        normalize_locale(locale)?,
        fallback_locale.map(normalize_locale).transpose()?,
    ))
}

/// Metadata needed by the registered SEO provider. It cannot carry editor source.
pub(crate) struct PageSeoMetadata {
    pub(crate) id: Uuid,
    pub(crate) status: PageStatus,
    pub(crate) requested_locale: String,
    pub(crate) effective_locale: String,
    pub(crate) translation: Option<PageTranslationResponse>,
    pub(crate) translations: Vec<PageTranslationResponse>,
    pub(crate) channel_slugs: Vec<String>,
}

impl PageSeoMetadata {
    fn from_page(
        page: page::Model,
        translations: &[page_translation::Model],
        channel_slugs: Vec<String>,
        locale: &str,
        fallback_locale: Option<&str>,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<Self> {
        let resolved = match publication {
            Some(policy) => {
                resolve_translation_candidates(translations, locale, policy.candidates(locale))
            }
            None => resolve_translation_record(translations, locale, fallback_locale),
        };
        Ok(Self {
            id: page.id,
            status: storage_to_status(&page.status)?,
            requested_locale: locale.to_owned(),
            effective_locale: resolved.effective_locale,
            translation: resolved.translation.map(page_translation_response),
            translations: translations
                .iter()
                .filter(|item| publication.is_none_or(|policy| policy.admits(&item.locale)))
                .map(page_translation_response)
                .collect(),
            channel_slugs,
        })
    }
}

impl PageService {
    #[instrument(skip(self, security))]
    pub async fn get(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<PageResponse> {
        self.get_with_locale_fallback(tenant_id, security, page_id, PLATFORM_FALLBACK_LOCALE, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn get_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> PagesResult<PageResponse> {
        let (locale, fallback_locale) = validate_page_read(&security, locale, fallback_locale)?;
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let response = Self::load_readable_page_by_id(
            &snapshot,
            tenant_id,
            &security,
            page_id,
            locale,
            fallback_locale,
            self.publication_locales.as_ref(),
        )
        .await?;
        snapshot.commit().await?;
        Ok(response)
    }

    /// Build a mutation acknowledgement from the write transaction without requiring
    /// a second `pages:read` grant. The caller has already authorized the specific
    /// create/update/publish action; source content is still filtered by
    /// `can_read_page_source`.
    pub(super) async fn get_page_response_for_authorized_mutation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: &str,
    ) -> PagesResult<PageResponse> {
        let locale = normalize_locale(locale)?;
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))?;
        Self::load_working_page_response(txn, security, page, locale, None, None).await
    }

    /// Read the working page within the caller's transaction. In a write
    /// transaction, this also acknowledges the accepted revision before a later
    /// writer can change the body or site symbol catalog.
    pub(super) async fn get_with_locale_fallback_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> PagesResult<PageResponse> {
        let (locale, fallback_locale) = validate_page_read(security, locale, fallback_locale)?;
        Self::load_readable_page_by_id(
            txn,
            tenant_id,
            security,
            page_id,
            locale,
            fallback_locale,
            None,
        )
        .await
    }

    async fn load_readable_page_by_id(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: String,
        fallback_locale: Option<String>,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<PageResponse> {
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))?;
        if !can_read_non_public_pages(security)
            && storage_to_status(&page.status)? != PageStatus::Published
        {
            return Err(PagesError::forbidden("Permission denied"));
        }
        Self::load_working_page_response(txn, security, page, locale, fallback_locale, publication)
            .await
    }

    async fn load_working_page_response(
        txn: &DatabaseTransaction,
        security: &SecurityContext,
        page: page::Model,
        locale: String,
        fallback_locale: Option<String>,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<PageResponse> {
        let channel_slugs = Self::load_channel_slugs(txn, page.tenant_id, page.id).await?;
        if let Some(policy) = publication {
            policy.verify_scope(page.tenant_id, policy.channel_slug())?;
            if !is_page_visible_for_channel(&channel_slugs, policy.channel_slug()) {
                return Err(PagesError::publication_not_visible());
            }
        }
        let translations = Self::load_translations(txn, page.tenant_id, page.id).await?;
        // Load working copies only for a principal who may save or publish them.
        let include_drafts = can_read_page_source(security, page.author_id);
        let (bodies, drafts) = if include_drafts {
            (
                Self::load_bodies_on(txn, page.tenant_id, page.id).await?,
                Self::load_drafts_on(txn, page.tenant_id, page.id).await?,
            )
        } else {
            (Vec::new(), Vec::new())
        };
        Self::build_page_response(
            txn,
            security,
            page,
            translations,
            bodies,
            drafts,
            include_drafts,
            PageResponseParts {
                channel_slugs,
                locale,
                fallback_locale,
                publication_locales: publication.cloned(),
            },
        )
        .await
    }

    /// Compose an editor's transient document with this page's currently
    /// assigned layout. The client cannot supply a layout key or use a locale
    /// fallback. Nothing is written and no management grant is implied.
    pub(crate) async fn preview_assigned_page_layout(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: &str,
        document: &str,
    ) -> PagesResult<Option<serde_json::Value>> {
        enforce_scope(security, Resource::Pages, Action::Read)?;
        if !can_read_non_public_pages(security) {
            return Err(PagesError::forbidden("Permission denied"));
        }
        let locale = normalize_locale(locale)?;
        let tx = begin_page_read_snapshot(&self.db).await?;
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(&tx)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))?;
        if !can_read_page_source(security, page.author_id) {
            return Err(PagesError::forbidden("Permission denied"));
        }
        let has_translation = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .filter(page_translation::Column::Locale.eq(&locale))
            .count(&tx)
            .await?
            != 0;
        let result = if has_translation {
            let key = if page.template.is_empty() {
                "default"
            } else {
                page.template.as_str()
            };
            Some(
                crate::services::PageTemplateService::compose_assigned_preview_document(
                    self.builder_computations.static_landing()?,
                    &tx,
                    tenant_id,
                    key,
                    &locale,
                    document,
                )
                .await?,
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(result)
    }

    /// Read one saved working document and its assigned layout from a single
    /// snapshot. No caller-supplied body or template may enter this path.
    pub(crate) async fn saved_page_preview(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        page_id: Uuid,
        locale: &str,
    ) -> PagesResult<Option<(PageResponse, serde_json::Value)>> {
        // As with the ordinary page read, public readers must not be able
        // to distinguish absent pages from existing unpublished ones.
        if !can_read_non_public_pages(security) {
            return Err(PagesError::forbidden("Permission denied"));
        }
        let locale = normalize_locale(locale)?;
        let tx = begin_page_read_snapshot(&self.db).await?;
        let page = self
            .get_with_locale_fallback_in_tx(&tx, tenant_id, security, page_id, &locale, None)
            .await?;
        if !page.document_readable {
            return Err(PagesError::forbidden("Permission denied"));
        }
        let body = page.body.as_ref().filter(|body| {
            page.effective_locale.as_deref() == Some(locale.as_str())
                && body.locale == locale
                && body.format == rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT
        });
        let preview = if let Some(body) = body {
            let document = crate::services::PageTemplateService::compose_preview_document(
                self.builder_computations.static_landing()?,
                &tx,
                tenant_id,
                &page.template,
                &locale,
                &body.content,
            )
            .await?;
            Some((page, document))
        } else {
            None
        };
        tx.commit().await?;
        Ok(preview)
    }

    /// Resolves the page a storefront route names by its slug.
    ///
    /// Only a published page is returned, whoever asks: an unpublished page has no public
    /// route, and an author reads it by id ([`Self::get_with_locale_fallback`]). The document
    /// of the page is included for a caller that may read the page source, as on the by-id
    /// read.
    #[instrument(skip(self, security))]
    pub async fn get_by_slug_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
        fallback_locale: Option<&str>,
    ) -> PagesResult<Option<PageResponse>> {
        self.find_published_by_slug(
            tenant_id,
            security,
            locale,
            slug,
            fallback_locale,
            PublishedSlugVisibility::AnyChannel,
        )
        .await
    }

    /// Resolve a public slug only among publications visible in the request channel.
    /// A missing channel admits unrestricted pages, not every channel.
    #[instrument(skip(self, security))]
    pub async fn get_public_by_slug_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> PagesResult<Option<PageResponse>> {
        self.find_published_by_slug(
            tenant_id,
            security,
            locale,
            slug,
            fallback_locale,
            PublishedSlugVisibility::PublicChannel(channel_slug),
        )
        .await
    }

    async fn find_published_by_slug(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
        fallback_locale: Option<&str>,
        visibility: PublishedSlugVisibility<'_>,
    ) -> PagesResult<Option<PageResponse>> {
        let (requested_locale, fallback_locale) =
            validate_page_read(&security, locale, fallback_locale)?;
        let slug = normalize_slug(slug)?;
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let response = Self::find_published_by_slug_in_snapshot(
            &snapshot,
            tenant_id,
            &security,
            requested_locale,
            slug,
            fallback_locale.as_deref(),
            visibility,
            self.publication_locales.as_ref(),
        )
        .await?;
        snapshot.commit().await?;
        Ok(response)
    }

    async fn find_published_by_slug_in_snapshot(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        requested_locale: String,
        slug: String,
        fallback_locale: Option<&str>,
        visibility: PublishedSlugVisibility<'_>,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<Option<PageResponse>> {
        if let Some(policy) = publication {
            let PublishedSlugVisibility::PublicChannel(channel_slug) = visibility else {
                return Err(PagesError::validation(
                    "Publication read requires public channel visibility",
                ));
            };
            policy.verify_scope(tenant_id, channel_slug)?;
        }
        let published_pages = page::Entity::find()
            .select_only()
            .column(page::Column::Id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .filter(page::Column::Status.eq(status_to_storage(&PageStatus::Published)));
        let published_pages = match visibility {
            PublishedSlugVisibility::AnyChannel => published_pages,
            PublishedSlugVisibility::PublicChannel(channel_slug) => {
                apply_public_page_channel_filter(published_pages, tenant_id, channel_slug)
            }
        }
        .into_query();
        let candidates = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::Slug.eq(&slug))
            .filter(page_translation::Column::PageId.in_subquery(published_pages))
            .all(snapshot)
            .await?;
        let resolved = match publication {
            Some(policy) => resolve_translation_candidates(
                &candidates,
                &requested_locale,
                policy.candidates(&requested_locale),
            ),
            None => resolve_translation_record(&candidates, &requested_locale, fallback_locale),
        };
        let Some(translation) = resolved.translation else {
            return Ok(None);
        };

        let Some(page) = page::Entity::find_by_id(translation.page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(snapshot)
            .await?
        else {
            return Ok(None);
        };
        if storage_to_status(&page.status)? != PageStatus::Published {
            return Ok(None);
        }
        let channel_slugs = Self::load_channel_slugs(snapshot, tenant_id, page.id).await?;
        if let PublishedSlugVisibility::PublicChannel(channel_slug) = visibility
            && !is_page_visible_for_channel(&channel_slugs, channel_slug)
        {
            return Ok(None);
        }
        let translations = Self::load_translations(snapshot, tenant_id, page.id).await?;
        let bodies = if can_read_page_source(security, page.author_id) {
            Self::load_bodies_on(snapshot, tenant_id, page.id).await?
        } else {
            Vec::new()
        };
        let mut response = Self::build_page_response(
            snapshot,
            security,
            page,
            translations,
            bodies,
            Vec::new(),
            false,
            PageResponseParts {
                channel_slugs,
                locale: resolved.effective_locale.clone(),
                fallback_locale: None,
                publication_locales: publication.cloned(),
            },
        )
        .await?;
        if response.effective_locale.as_deref() != Some(resolved.effective_locale.as_str())
            || response
                .translation
                .as_ref()
                .and_then(|translation| translation.slug.as_deref())
                != Some(slug.as_str())
        {
            return Ok(None);
        }
        response.requested_locale = Some(requested_locale);
        Ok(Some(response))
    }

    #[instrument(skip(self, security))]
    pub async fn get_by_slug(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        slug: &str,
    ) -> PagesResult<Option<PageResponse>> {
        self.get_by_slug_with_locale_fallback(tenant_id, security, locale, slug, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn list(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        filter: ListPagesFilter,
    ) -> PagesResult<(Vec<PageListItem>, u64)> {
        enforce_scope(&security, Resource::Pages, Action::List)?;
        let locale = filter
            .locale
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let mut select = page::Entity::find().filter(page::Column::TenantId.eq(tenant_id));
        if !can_read_non_public_pages(&security) {
            if matches!(
                filter.status,
                Some(ref status) if status != &PageStatus::Published
            ) {
                return Ok((Vec::new(), 0));
            }
            select =
                select.filter(page::Column::Status.eq(status_to_storage(&PageStatus::Published)));
        }
        if let Some(status) = filter.status {
            select = select.filter(page::Column::Status.eq(status_to_storage(&status)));
        }
        if filter.has_unpublished_edits {
            use sea_orm::ExprTrait;

            // The very existence of a draft follows the same read authority as its content.
            if enforce_scope(&security, Resource::Pages, Action::Read).is_err() {
                return Ok((Vec::new(), 0));
            }
            if !can_read_page_source(&security, None) {
                let Some(owner) = security
                    .user_id
                    .filter(|id| can_read_page_source(&security, Some(*id)))
                else {
                    return Ok((Vec::new(), 0));
                };
                select = select.filter(page::Column::AuthorId.eq(owner));
            }
            // Join exact translations and select page identities, not draft rows:
            // more than one edited locale must not duplicate a page or its total.
            let drafts = Query::select()
                .column((page_body_draft::Entity, page_body_draft::Column::PageId))
                .from(page_body_draft::Entity)
                .inner_join(
                    page_translation::Entity,
                    Condition::all()
                        .add(
                            Expr::col((
                                page_translation::Entity,
                                page_translation::Column::TenantId,
                            ))
                            .equals((page_body_draft::Entity, page_body_draft::Column::TenantId)),
                        )
                        .add(
                            Expr::col((page_translation::Entity, page_translation::Column::PageId))
                                .equals((page_body_draft::Entity, page_body_draft::Column::PageId)),
                        )
                        .add(
                            Expr::col((page_translation::Entity, page_translation::Column::Locale))
                                .equals((page_body_draft::Entity, page_body_draft::Column::Locale)),
                        ),
                )
                .and_where(page_body_draft::Column::TenantId.eq(tenant_id))
                .to_owned();
            select = select.filter(page::Column::Id.in_subquery(drafts));
        }
        if let Some(template) = filter.template {
            select = select.filter(page::Column::Template.eq(template));
        }
        self.page_list_from_select(
            tenant_id,
            select,
            locale,
            None,
            filter.page,
            filter.per_page,
        )
        .await
    }

    #[instrument(skip(self))]
    pub async fn list_public_visible(
        &self,
        tenant_id: Uuid,
        filter: ListPagesFilter,
        channel_slug: Option<&str>,
    ) -> PagesResult<(Vec<PageListItem>, u64)> {
        self.list_public_visible_with_locale_fallback(tenant_id, filter, None, channel_slug)
            .await
    }

    #[instrument(skip(self))]
    pub async fn list_public_visible_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        filter: ListPagesFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> PagesResult<(Vec<PageListItem>, u64)> {
        let locale = filter
            .locale
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if filter.has_unpublished_edits
            || filter
                .status
                .is_some_and(|status| status != PageStatus::Published)
        {
            return Ok((Vec::new(), 0));
        }
        let mut select = page::Entity::find()
            .filter(page::Column::TenantId.eq(tenant_id))
            .filter(page::Column::Status.eq(status_to_storage(&PageStatus::Published)));
        if let Some(template) = filter.template {
            select = select.filter(page::Column::Template.eq(template));
        }
        select = apply_public_page_channel_filter(select, tenant_id, channel_slug);
        if let Some(policy) = &self.publication_locales {
            policy.verify_scope(tenant_id, channel_slug)?;
            let candidates = policy.candidates(&locale);
            if candidates.is_empty() {
                return Ok((Vec::new(), 0));
            }
            let ids = page_translation::Entity::find()
                .select_only()
                .column(page_translation::Column::PageId)
                .filter(page_translation::Column::TenantId.eq(tenant_id))
                .filter(page_translation::Column::Locale.is_in(candidates))
                .into_query();
            select = select.filter(page::Column::Id.in_subquery(ids));
        }
        self.page_list_from_select(
            tenant_id,
            select,
            locale,
            fallback_locale,
            filter.page,
            filter.per_page,
        )
        .await
    }

    async fn page_list_from_select(
        &self,
        tenant_id: Uuid,
        select: sea_orm::Select<page::Entity>,
        locale: String,
        fallback_locale: Option<String>,
        page_number: u64,
        per_page: u64,
    ) -> PagesResult<(Vec<PageListItem>, u64)> {
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let result = Self::page_list_from_snapshot(
            &snapshot,
            tenant_id,
            select,
            &locale,
            fallback_locale.as_deref(),
            page_number,
            per_page,
            self.publication_locales.as_ref(),
        )
        .await?;
        snapshot.commit().await?;
        Ok(result)
    }

    async fn page_list_from_snapshot(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        select: sea_orm::Select<page::Entity>,
        locale: &str,
        fallback_locale: Option<&str>,
        page_number: u64,
        per_page: u64,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<(Vec<PageListItem>, u64)> {
        let per_page = normalize_page_list_size(per_page);
        // Keep the count, membership and projected fields in the same committed view,
        // even when a publish or channel update lands between queries.
        let paginator = select
            .order_by_desc(page::Column::UpdatedAt)
            .order_by_desc(page::Column::Id)
            .paginate(snapshot, per_page);
        let total = paginator.num_items().await?;
        let index = page_number.saturating_sub(1);
        if index >= total.div_ceil(per_page) {
            return Ok((Vec::new(), total));
        }
        let pages = paginator.fetch_page(index).await?;
        let items = Self::page_list_items(
            snapshot,
            tenant_id,
            pages,
            locale,
            fallback_locale,
            publication,
        )
        .await?;
        Ok((items, total))
    }

    /// Maps page rows to list items with their resolved translation and channels.
    async fn page_list_items(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        pages: Vec<page::Model>,
        locale: &str,
        fallback_locale: Option<&str>,
        publication: Option<&crate::PagePublicationLocales>,
    ) -> PagesResult<Vec<PageListItem>> {
        let page_ids: Vec<Uuid> = pages.iter().map(|item| item.id).collect();
        let translations_map = Self::load_translations_map(snapshot, tenant_id, &page_ids).await?;
        let channel_slugs_map =
            Self::load_channel_slugs_map(snapshot, tenant_id, &page_ids).await?;

        let mut items = Vec::with_capacity(pages.len());
        for page in pages {
            let translations = translations_map.get(&page.id).cloned().unwrap_or_default();
            let resolved = match publication {
                Some(policy) => {
                    resolve_translation_candidates(&translations, locale, policy.candidates(locale))
                }
                None => resolve_translation_record(&translations, locale, fallback_locale),
            };
            items.push(PageListItem {
                id: page.id,
                version: page.version,
                status: storage_to_status(&page.status)?,
                template: page.template.clone(),
                title: resolved.translation.map(|item| item.title.clone()),
                slug: resolved.translation.map(|item| item.slug.clone()),
                effective_locale: resolved.translation.map(|_| resolved.effective_locale),
                channel_slugs: channel_slugs_map.get(&page.id).cloned().unwrap_or_default(),
                updated_at: page.updated_at.to_string(),
            });
        }
        Ok(items)
    }

    /// Internal SEO read: metadata and channels only, independently of authoring state.
    pub(crate) async fn seo_metadata_by_id(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        fallback_locale: &str,
    ) -> PagesResult<Option<PageSeoMetadata>> {
        let locale = normalize_locale(locale)?;
        let fallback_locale = normalize_locale(fallback_locale)?;
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let page = page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(&snapshot)
            .await?;
        let result = if let Some(page) = page {
            let translations = Self::load_translations(&snapshot, tenant_id, page_id).await?;
            let channels = Self::load_channel_slugs(&snapshot, tenant_id, page_id).await?;
            Some(PageSeoMetadata::from_page(
                page,
                &translations,
                channels,
                &locale,
                Some(&fallback_locale),
                self.publication_locales.as_ref(),
            )?)
        } else {
            None
        };
        snapshot.commit().await?;
        Ok(result)
    }

    /// Keyset scan of published pages ordered `updated_at DESC, id DESC`, for batch
    /// readers (SEO bulk). `after` is the opaque cursor from the previous page; the
    /// returned cursor is `None` when the scan is finished.
    pub(crate) async fn scan_published_pages(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: &str,
        after: Option<&str>,
        limit: u64,
    ) -> PagesResult<(Vec<PageSeoMetadata>, Option<String>)> {
        self.scan_published_pages_inner(tenant_id, locale, fallback_locale, after, limit, false)
            .await
    }

    /// Same keyset as `scan_published_pages`, restricted to pages visible without a
    /// channel (the public storefront scope with no channel slug). Used by the sitemap,
    /// which must not list channel-restricted pages.
    pub(crate) async fn scan_public_published_pages(
        &self,
        tenant_id: Uuid,
        locale: &str,
        after: Option<&str>,
        limit: u64,
    ) -> PagesResult<(Vec<PageSeoMetadata>, Option<String>)> {
        self.scan_published_pages_inner(tenant_id, locale, locale, after, limit, true)
            .await
    }

    async fn scan_published_pages_inner(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: &str,
        after: Option<&str>,
        limit: u64,
        public_only: bool,
    ) -> PagesResult<(Vec<PageSeoMetadata>, Option<String>)> {
        let locale = normalize_locale(locale)?;
        let fallback_locale = normalize_locale(fallback_locale)?;
        let limit = normalize_page_list_size(limit);
        let mut select = page::Entity::find()
            .filter(page::Column::TenantId.eq(tenant_id))
            .filter(page::Column::Status.eq(status_to_storage(&PageStatus::Published)));
        if public_only {
            select = apply_public_page_channel_filter(select, tenant_id, None);
        }
        if let Some(raw) = after {
            let cursor = PublishedPageCursor::decode(raw)?;
            select = select.filter(
                Condition::any()
                    .add(page::Column::UpdatedAt.lt(cursor.updated_at))
                    .add(
                        Condition::all()
                            .add(page::Column::UpdatedAt.eq(cursor.updated_at))
                            .add(page::Column::Id.lt(cursor.id)),
                    ),
            );
        }
        let snapshot = begin_page_read_snapshot(&self.db).await?;
        let mut pages = select
            .order_by_desc(page::Column::UpdatedAt)
            .order_by_desc(page::Column::Id)
            .limit(limit + 1)
            .all(&snapshot)
            .await?;
        let has_next_page = pages.len() as u64 > limit;
        pages.truncate(limit as usize);
        let next_cursor = if has_next_page {
            pages
                .last()
                .map(PublishedPageCursor::from_page)
                .map(|cursor| cursor.encode())
        } else {
            None
        };
        let page_ids: Vec<_> = pages.iter().map(|page| page.id).collect();
        let mut translations = Self::load_translations_map(&snapshot, tenant_id, &page_ids).await?;
        let mut channels = Self::load_channel_slugs_map(&snapshot, tenant_id, &page_ids).await?;
        let items = pages
            .into_iter()
            .map(|page| {
                let page_translations = translations.remove(&page.id).unwrap_or_default();
                let page_channels = channels.remove(&page.id).unwrap_or_default();
                PageSeoMetadata::from_page(
                    page,
                    &page_translations,
                    page_channels,
                    &locale,
                    Some(&fallback_locale),
                    self.publication_locales.as_ref(),
                )
            })
            .collect::<PagesResult<Vec<_>>>()?;
        snapshot.commit().await?;
        Ok((items, next_cursor))
    }

    pub(super) async fn find_page(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<page::Model> {
        page::Entity::find_by_id(page_id)
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))
    }

    async fn load_translations<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<page_translation::Model>> {
        Ok(page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .all(conn)
            .await?)
    }

    async fn load_translations_map(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        page_ids: &[Uuid],
    ) -> PagesResult<HashMap<Uuid, Vec<page_translation::Model>>> {
        if page_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let translations = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.is_in(page_ids.to_vec()))
            .all(snapshot)
            .await?;
        let mut map: HashMap<Uuid, Vec<page_translation::Model>> = HashMap::new();
        for translation in translations {
            map.entry(translation.page_id)
                .or_default()
                .push(translation);
        }
        Ok(map)
    }

    async fn load_channel_slugs<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<String>> {
        let records = page_channel_visibility::Entity::find()
            .filter(page_channel_visibility::Column::TenantId.eq(tenant_id))
            .filter(page_channel_visibility::Column::PageId.eq(page_id))
            .order_by_asc(page_channel_visibility::Column::ChannelSlug)
            .all(conn)
            .await?;
        Ok(records.into_iter().map(|item| item.channel_slug).collect())
    }

    async fn load_channel_slugs_map(
        snapshot: &DatabaseTransaction,
        tenant_id: Uuid,
        page_ids: &[Uuid],
    ) -> PagesResult<HashMap<Uuid, Vec<String>>> {
        if page_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let records = page_channel_visibility::Entity::find()
            .filter(page_channel_visibility::Column::TenantId.eq(tenant_id))
            .filter(page_channel_visibility::Column::PageId.is_in(page_ids.to_vec()))
            .order_by_asc(page_channel_visibility::Column::ChannelSlug)
            .all(snapshot)
            .await?;
        let mut map: HashMap<Uuid, Vec<String>> = HashMap::new();
        for record in records {
            map.entry(record.page_id)
                .or_default()
                .push(record.channel_slug);
        }
        Ok(map)
    }

    pub(super) async fn load_bodies(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<page_body::Model>> {
        Self::load_bodies_on(&self.db, tenant_id, page_id).await
    }

    async fn load_bodies_on<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<page_body::Model>> {
        Ok(page_body::Entity::find()
            .filter(page_body::Column::TenantId.eq(tenant_id))
            .filter(page_body::Column::PageId.eq(page_id))
            .all(conn)
            .await?)
    }

    pub(super) async fn load_drafts(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<page_body_draft::Model>> {
        Self::load_drafts_on(&self.db, tenant_id, page_id).await
    }

    async fn load_drafts_on<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<page_body_draft::Model>> {
        Ok(page_body_draft::Entity::find()
            .filter(page_body_draft::Column::TenantId.eq(tenant_id))
            .filter(page_body_draft::Column::PageId.eq(page_id))
            .all(conn)
            .await?)
    }

    /// Working copies of every locale (current bodies overlaid by drafts).
    pub(super) async fn load_working_bodies(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Vec<WorkingBody>> {
        let bodies = self.load_bodies(tenant_id, page_id).await?;
        let drafts = self.load_drafts(tenant_id, page_id).await?;
        Ok(merge_working_bodies(&bodies, &drafts))
    }

    async fn build_page_response<C: ConnectionTrait>(
        conn: &C,
        security: &SecurityContext,
        page: page::Model,
        mut translations: Vec<page_translation::Model>,
        bodies: Vec<page_body::Model>,
        drafts: Vec<page_body_draft::Model>,
        include_drafts: bool,
        parts: PageResponseParts,
    ) -> PagesResult<PageResponse> {
        let translation = if let Some(policy) = &parts.publication_locales {
            translations.retain(|entry| policy.admits(&entry.locale));
            let resolved = resolve_translation_candidates(
                &translations,
                &parts.locale,
                policy.candidates(&parts.locale),
            );
            if resolved.translation.is_none() {
                return Err(PagesError::publication_not_visible());
            }
            resolved
        } else {
            resolve_translation_record(
                &translations,
                &parts.locale,
                parts.fallback_locale.as_deref(),
            )
        };
        // The body is the authoring document, not render authority: readers without source
        // authority get none, whatever the caller loaded. They render the published landing
        // artifact (`PageBuilderArtifactService::load_public_bound_artifact_with_fallback`).
        let document_readable = can_read_page_source(security, page.author_id);
        let mut response_body = if document_readable {
            translation.translation.and_then(|_| {
                let locale = translation.effective_locale.as_str();
                if include_drafts && let Some(draft) = body_for_locale_draft(&drafts, locale) {
                    return Some(page_body_response(
                        &WorkingBody::from(draft),
                        PageBodyState::Draft,
                    ));
                }
                body_for_locale(&bodies, locale).map(|body| {
                    page_body_response(&WorkingBody::from(body), PageBodyState::Current)
                })
            })
        } else {
            None
        };
        // The site symbol catalog is shared across pages: the document's embedded
        // `flySymbols` block is a working cache and the stored catalog wins on
        // every read, so the working copy is shown with the definitions a save or a publish
        // would use. A body is present here only for a reader that may save or publish it.
        if include_drafts && let Some(response_body) = response_body.as_mut() {
            let symbols = super::symbols::load_site_symbols_by_locale(conn, page.tenant_id)
                .await?
                .remove(&response_body.locale)
                .unwrap_or_default();
            let merged = super::symbols::replace_symbol_block(&response_body.content, symbols)?;
            if merged != response_body.content {
                response_body.content_json = serde_json::from_str(&merged).ok();
                response_body.content = merged;
            }
        }
        let effective_locale = translation
            .translation
            .map(|_| translation.effective_locale.clone());
        let available_locales = available_locales(&translations);
        // Use the same source permission as the body. A route that did not read drafts
        // must not tell clients there are none. Locale identities never use fallback.
        let saved_draft_locales = (document_readable && include_drafts).then(|| {
            let draft_locales: std::collections::BTreeSet<_> = drafts
                .iter()
                .filter_map(|draft| rustok_api::normalize_locale_tag(&draft.locale))
                .collect();
            available_locales
                .iter()
                .filter(|locale| draft_locales.contains(locale.as_str()))
                .cloned()
                .collect()
        });
        Ok(PageResponse {
            id: page.id,
            version: page.version,
            status: storage_to_status(&page.status)?,
            requested_locale: Some(parts.locale),
            effective_locale,
            available_locales,
            template: page.template,
            created_at: page.created_at.to_string(),
            updated_at: page.updated_at.to_string(),
            published_at: page.published_at.map(|value| value.to_string()),
            translation: translation.translation.map(page_translation_response),
            translations: translations.iter().map(page_translation_response).collect(),
            body: response_body,
            document_readable,
            saved_draft_locales,
            channel_slugs: parts.channel_slugs,
            metadata: page.metadata,
        })
    }
}

/// Opaque keyset cursor for `scan_published_pages`: `<updated_at RFC 3339>|<page id>`.
pub(crate) struct PublishedPageCursor {
    pub(crate) updated_at: DateTimeWithTimeZone,
    pub(crate) id: Uuid,
}

impl PublishedPageCursor {
    pub(crate) fn from_page(page: &page::Model) -> Self {
        Self {
            updated_at: page.updated_at,
            id: page.id,
        }
    }

    pub(crate) fn encode(&self) -> String {
        format!(
            "{}|{}",
            self.updated_at.to_rfc3339_opts(SecondsFormat::Nanos, false),
            self.id
        )
    }

    pub(crate) fn decode(raw: &str) -> PagesResult<Self> {
        let invalid = || PagesError::validation("Invalid published page scan cursor");
        let (updated_at, id) = raw.split_once('|').ok_or_else(invalid)?;
        Ok(Self {
            updated_at: DateTime::parse_from_rfc3339(updated_at).map_err(|_| invalid())?,
            id: Uuid::parse_str(id).map_err(|_| invalid())?,
        })
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use crate::{CreatePageInput, PageTranslationInput, PatchPageMetadataInput};
    use rustok_test_utils::{mock_non_durable_event_bus, mock_transactional_event_bus};
    use sea_orm::{ConnectOptions, Database};
    use sea_orm_migration::SchemaManager;

    #[tokio::test]
    async fn concurrent_channel_change_keeps_page_reads_consistent_and_fallback_available()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let path =
            std::env::temp_dir().join(format!("pages_list_snapshot_{}.sqlite", Uuid::new_v4()));
        let mut options = ConnectOptions::new(format!("sqlite:file:{}?mode=rwc", path.display()));
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let reader = Database::connect(options.clone()).await?;
        // Allow the independent editor to commit while the reader's snapshot is open.
        reader
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await?;
        let writer = Database::connect(options).await?;
        let manager = SchemaManager::new(&writer);
        for migration in crate::migrations::migrations() {
            migration.up(&manager).await?;
        }

        let tenant_id = Uuid::new_v4();
        let pages = PageService::new(writer, mock_non_durable_event_bus());
        let translation = |locale: &str, title: &str| PageTranslationInput {
            locale: locale.into(),
            title: title.into(),
            slug: Some("about".into()),
            meta_title: None,
            meta_description: None,
        };
        let mut published = Vec::new();
        for (locale, title) in [("en", "Fallback title"), ("fr", "Old title")] {
            let draft = pages
                .create(
                    tenant_id,
                    SecurityContext::system(),
                    CreatePageInput {
                        translations: vec![translation(locale, title)],
                        channel_slugs: Some(vec!["web".into()]),
                        template: None,
                        body: None,
                        publish: false,
                    },
                )
                .await?;
            published.push(
                pages
                    .publish_non_builder_if_current(
                        tenant_id,
                        SecurityContext::system(),
                        draft.id,
                        Some(draft.version),
                    )
                    .await?,
            );
        }
        let fallback_page = &published[0];
        let published = &published[1];

        let select = apply_public_page_channel_filter(
            page::Entity::find()
                .filter(page::Column::TenantId.eq(tenant_id))
                .filter(page::Column::Status.eq(status_to_storage(&PageStatus::Published))),
            tenant_id,
            Some("web"),
        );
        let snapshot = begin_page_read_snapshot(&reader).await?;
        assert_eq!(select.clone().count(&snapshot).await?, 2);
        pages
            .patch_metadata(
                tenant_id,
                SecurityContext::system(),
                published.id,
                PatchPageMetadataInput {
                    expected_version: published.version,
                    translations: Some(vec![translation("fr", "New title")]),
                    channel_slugs: Some(vec!["mobile".into()]),
                    template: None,
                },
            )
            .await?;

        let old_page = PageService::find_published_by_slug_in_snapshot(
            &snapshot,
            tenant_id,
            &SecurityContext::public_read(),
            "fr".into(),
            "about".into(),
            Some("en"),
            PublishedSlugVisibility::PublicChannel(Some("web")),
            None,
        )
        .await?
        .expect("French page in the original snapshot");
        assert_eq!(old_page.id, published.id);
        assert_eq!(old_page.effective_locale.as_deref(), Some("fr"));
        assert_eq!(old_page.channel_slugs, ["web"]);
        let old_by_id = pages
            .get_with_locale_fallback_in_tx(
                &snapshot,
                tenant_id,
                &SecurityContext::system(),
                published.id,
                "fr",
                None,
            )
            .await?;
        assert_eq!(old_by_id.version, old_page.version);
        assert_eq!(old_by_id.channel_slugs, old_page.channel_slugs);

        let (items, total) = PageService::page_list_from_snapshot(
            &snapshot, tenant_id, select, "fr", None, 1, 2, None,
        )
        .await?;
        assert_eq!(total, 2);
        let old_item = items
            .iter()
            .find(|item| item.id == published.id)
            .expect("old list item");
        assert_eq!(old_item.version, published.version);
        assert_eq!(old_item.title.as_deref(), Some("Old title"));
        assert_eq!(old_item.channel_slugs, ["web"]);
        snapshot.commit().await?;

        let reads = PageService::new(reader, mock_transactional_event_bus());
        let next_page = reads
            .get_public_by_slug_with_locale_fallback(
                tenant_id,
                SecurityContext::public_read(),
                "fr",
                "about",
                Some("en"),
                Some("web"),
            )
            .await?
            .expect("English fallback remains visible on web");
        assert_eq!(next_page.id, fallback_page.id);
        assert_eq!(next_page.requested_locale.as_deref(), Some("fr"));
        assert_eq!(next_page.effective_locale.as_deref(), Some("en"));
        let next_by_id = reads
            .get_with_locale_fallback(
                tenant_id,
                SecurityContext::system(),
                published.id,
                "fr",
                None,
            )
            .await?;
        assert_eq!(next_by_id.channel_slugs, ["mobile"]);
        assert!(next_by_id.version > old_by_id.version);

        let filter = ListPagesFilter {
            locale: Some("fr".into()),
            page: 1,
            per_page: 1,
            ..Default::default()
        };
        let (items, total) = reads
            .list_public_visible(tenant_id, filter.clone(), Some("web"))
            .await?;
        assert_eq!(total, 1);
        assert_eq!(items[0].id, fallback_page.id);
        let (items, total) = reads
            .list_public_visible(tenant_id, filter, Some("mobile"))
            .await?;
        assert_eq!(total, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title.as_deref(), Some("New title"));
        assert_eq!(items[0].channel_slugs, ["mobile"]);
        drop(reads);
        drop(pages);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
