use sea_orm::{
    QueryTrait,
    sea_query::{Expr, Func},
};

use super::*;

impl PostService {
    /// Public keyset page of published posts, ordered `(is_pinned DESC, pinned_at DESC
    /// NULLS LAST, published_at DESC, id DESC)` — see `order_public_post_list`. Fetches
    /// one extra row to learn whether another page exists, so the list never counts rows.
    /// The returned cursor carries the full sort key, so pinned rows cannot make the
    /// listing skip or repeat entries between pages.
    #[instrument(skip(self))]
    pub async fn list_public_visible_keyset(
        &self,
        tenant_id: Uuid,
        query: PublicPostsPageQuery,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<PublicPostPage> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        let locale = query
            .locale
            .clone()
            .or_else(|| fallback_locale.map(str::to_string))
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let per_page = u64::from(query.per_page());

        if !self
            .channel_is_public_visible(tenant_id, channel_slug)
            .await?
        {
            return Ok(PublicPostPage {
                items: Vec::new(),
                next_cursor: None,
            });
        }

        let mut select = published_listing(tenant_id);

        if let Some(ref tag) = query.tag {
            let Some(tag_id) = resolve_tag_id_for_posts(
                &*self.taxonomy_port,
                &self.db,
                tenant_id,
                tag,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?
            else {
                return Ok(PublicPostPage {
                    items: Vec::new(),
                    next_cursor: None,
                });
            };
            select = apply_tag_filter(select, tenant_id, tag_id);
        }
        if let Some(author_id) = query.author_id {
            select = select.filter(blog_post::Column::AuthorId.eq(author_id));
        }
        if let Some(category_id) = query.category_id {
            select = select.filter(blog_post::Column::CategoryId.eq(category_id));
        }
        if let Some(after) = query.after {
            select = select.filter(public_post_after_condition(&after));
        }

        select = apply_public_post_channel_filter(select, tenant_id, channel_slug);
        let mut posts = order_public_post_list(select)
            .limit(per_page + 1)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;

        let has_next_page = posts.len() as u64 > per_page;
        posts.truncate(per_page as usize);
        let next_cursor = if has_next_page {
            let last = posts.last().ok_or_else(|| {
                BlogError::invariant("Keyset page reported a next page without rows")
            })?;
            Some(public_post_cursor(last)?)
        } else {
            None
        };

        let items = self
            .summarize_posts(
                tenant_id,
                posts,
                locale,
                fallback_locale,
                true,
                channel_slug,
            )
            .await?;
        Ok(PublicPostPage { items, next_cursor })
    }

    /// Public homepage cards. The feature uses an explicit public slug or the
    /// owner's pinned-first rank; the recent window is ordered before LIMIT by the
    /// original publication timestamp and ID. No archive cursor is involved.
    pub async fn public_editorial_feed(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        featured_selection: crate::PublicFeaturedSelection<'_>,
        latest_selection: crate::PublicLatestSelection<'_>,
    ) -> BlogResult<crate::PublicEditorialFeed> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if !self
            .channel_is_public_visible(tenant_id, channel_slug)
            .await?
        {
            return Ok(crate::PublicEditorialFeed::default());
        }
        let base =
            apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, channel_slug);
        use crate::PublicFeaturedSelection;
        let feature_query = match featured_selection {
            PublicFeaturedSelection::Omit => None,
            PublicFeaturedSelection::Automatic => Some(order_public_post_list(base.clone())),
            PublicFeaturedSelection::Pinned => Some(order_public_post_list(
                base.clone().filter(blog_post::Column::IsPinned.eq(true)),
            )),
            PublicFeaturedSelection::ArticleSlug(slug) => {
                // Manual references are exact, canonical post slugs, not hrefs.
                // An invalid or unavailable selection never falls back to another story.
                (!slug.is_empty() && slug.len() <= 255 && normalize_slug(slug) == slug)
                    .then(|| base.clone().filter(blog_post::Column::Slug.eq(slug)))
            }
        };
        let featured = if let Some(select) = feature_query {
            let rows = select.limit(1).all(&self.db).await?;
            self.summarize_posts(
                tenant_id,
                rows,
                locale.clone(),
                fallback_locale.clone(),
                true,
                channel_slug,
            )
            .await?
            .into_iter()
            .next()
            .filter(|post| featured_selection != PublicFeaturedSelection::Pinned || post.is_pinned)
        } else {
            None
        };
        // Resolve through the same tenant-owned tag filter as the public archive,
        // but before the editorial LIMIT and independently of the featured story.
        let mut latest_query =
            (latest_selection != crate::PublicLatestSelection::Omit).then_some(base);
        if let Some(select) = latest_query.take() {
            let select = match latest_selection.category_id() {
                Some(id) => select.filter(blog_post::Column::CategoryId.eq(id)),
                None => select,
            };
            latest_query = match latest_selection.tag() {
                Some(tag) => resolve_tag_id_for_posts(
                    &*self.taxonomy_port,
                    &self.db,
                    tenant_id,
                    tag,
                    &locale,
                    fallback_locale.as_deref(),
                )
                .await?
                .map(|tag_id| apply_tag_filter(select, tenant_id, tag_id)),
                None => Some(select),
            };
        }
        let latest = if let Some(latest_query) = latest_query {
            let (select, limit) = match featured.as_ref() {
                Some(post) => (latest_query.filter(blog_post::Column::Id.ne(post.id)), 5),
                None => (latest_query, 6),
            };
            let rows = order_published_post_scan(select)
                .limit(limit)
                .all(&self.db)
                .await?;
            self.summarize_posts(tenant_id, rows, locale, fallback_locale, true, channel_slug)
                .await?
        } else {
            Vec::new()
        };
        Ok(crate::PublicEditorialFeed { featured, latest })
    }

    /// Restrict the owner-admitted category directory to categories containing
    /// at least one directly assigned article in the current public feed.
    /// This preserves taxonomy/depth ordering and never counts drafts,
    /// descendants' posts, or articles from another channel.
    pub async fn filter_public_directory_by_articles(
        &self,
        tenant_id: Uuid,
        channel_slug: Option<&str>,
        mut categories: Vec<crate::BlogCategoryDirectoryEntry>,
    ) -> BlogResult<Vec<crate::BlogCategoryDirectoryEntry>> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if categories.is_empty()
            || !self
                .channel_is_public_visible(tenant_id, channel_slug)
                .await?
        {
            return Ok(Vec::new());
        }

        let populated =
            apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, channel_slug)
                .filter(
                    blog_post::Column::CategoryId.is_in(categories.iter().map(|entry| entry.id)),
                )
                .select_only()
                .column(blog_post::Column::CategoryId)
                .distinct()
                .into_tuple::<Uuid>()
                .all(&self.db)
                .await?
                .into_iter()
                .collect::<std::collections::HashSet<_>>();
        categories.retain(|entry| populated.contains(&entry.id));
        Ok(categories)
    }

    /// Popular editorial tags are counted from visible public articles, not
    /// from the tenant-wide usage projection (which can include drafts).
    pub async fn public_tag_directory(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<Vec<crate::BlogTagDirectoryEntry>> {
        const DIRECTORY_LIMIT: u64 = 12;
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        enforce_scope(
            &SecurityContext::public_read(),
            Resource::Tags,
            Action::List,
        )?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if !self.taxonomy_port.is_available() {
            return Err(BlogError::TaxonomyUnavailable);
        }
        if !self
            .channel_is_public_visible(tenant_id, channel_slug)
            .await?
        {
            return Ok(Vec::new());
        }

        let public_posts =
            apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, channel_slug)
                .select_only()
                .column(blog_post::Column::Id)
                .into_query();
        let ids = blog_post_tag::Entity::find()
            .filter(blog_post_tag::Column::TenantId.eq(tenant_id))
            .filter(blog_post_tag::Column::PostId.in_subquery(public_posts))
            .select_only()
            .column(blog_post_tag::Column::TagId)
            .group_by(blog_post_tag::Column::TagId)
            .order_by_desc(Func::count(Expr::col(blog_post_tag::Column::PostId)))
            .order_by_asc(blog_post_tag::Column::TagId)
            .limit(DIRECTORY_LIMIT)
            .into_tuple::<Uuid>()
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let terms = self
            .taxonomy_port
            .load_tags_by_ids(
                (&self.db).into(),
                tenant_id,
                &ids,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;
        ids.into_iter()
            .filter_map(|id| {
                let term = terms.get(&id)?;
                if term.scope_type == "module" && term.scope_value.as_deref() != Some("blog") {
                    return None;
                }
                Some(
                    crate::services::tag::tag_effective_locale(term).map(|effective_locale| {
                        crate::BlogTagDirectoryEntry {
                            id,
                            name: term.name.clone(),
                            slug: term.slug.clone(),
                            effective_locale,
                        }
                    }),
                )
            })
            .collect()
    }

    /// The newest 25 public posts for RSS, independent of pin state and archive cursors.
    pub async fn list_public_feed_posts(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<Vec<PostSummary>> {
        const RSS_WINDOW: u64 = 25;
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if !self
            .channel_is_public_visible(tenant_id, channel_slug)
            .await?
        {
            return Ok(Vec::new());
        }
        let select =
            apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, channel_slug);
        let posts = order_published_post_scan(select)
            .limit(RSS_WINDOW)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        self.summarize_posts(
            tenant_id,
            posts,
            locale,
            fallback_locale,
            true,
            channel_slug,
        )
        .await
    }

    /// Newest public posts for a tenant-wide audience. Channel-targeted posts
    /// are ineligible because the consumer has no channel context. Unlike the
    /// storefront list, a digest ignores the mutable pin order.
    pub(crate) async fn latest_global_public_posts(
        &self,
        tenant_id: Uuid,
        locale: Option<&str>,
        since: Option<chrono::DateTime<chrono::Utc>>,
        limit: usize,
    ) -> BlogResult<Vec<PostSummary>> {
        let locale = normalize_locale(locale.unwrap_or(PLATFORM_FALLBACK_LOCALE))?;
        let mut select =
            apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, None);
        if let Some(since) = since {
            select = select.filter(blog_post::Column::PublishedAt.gt(since.fixed_offset()));
        }

        let posts = order_published_post_scan(select)
            .limit(limit.min(100) as u64)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        self.summarize_posts(tenant_id, posts, locale, None, true, None)
            .await
    }
}

/// Shared candidate set for reader-facing lists. Exclude untranslated rows
/// before applying limits so they do not consume a public result slot.
pub(super) fn published_listing(tenant_id: Uuid) -> Select<blog_post::Entity> {
    let translated_post_ids = Query::select()
        .column(blog_post_translation::Column::PostId)
        .from(blog_post_translation::Entity)
        .to_owned();
    blog_post::Entity::find()
        .filter(blog_post::Column::TenantId.eq(tenant_id))
        .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
        .filter(blog_post::Column::PublishedAt.is_not_null())
        .filter(blog_post::Column::Id.in_subquery(translated_post_ids))
}
