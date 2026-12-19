use rustok_api::PLATFORM_FALLBACK_LOCALE;
use rustok_core::PermissionScope;
use sea_orm::{PaginatorTrait, QueryTrait, sea_query::{Expr, Func}};

mod filters;
mod ordering;
mod related;
mod single;

pub(crate) use ordering::*;

use super::*;
use filters::{apply_post_slug_filter, apply_post_title_filter, prepare_post_list_text_filters};

impl PostService {
    #[instrument(skip(self, security))]
    pub async fn list_posts(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: PostListQuery,
    ) -> BlogResult<PostListResponse> {
        self.list_posts_with_locale_fallback(tenant_id, security, query, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn list_posts_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: PostListQuery,
        fallback_locale: Option<&str>,
    ) -> BlogResult<PostListResponse> {
        self.list_posts_with_locale_fallback_on_channel(
            tenant_id,
            security,
            query,
            fallback_locale,
            None,
        )
        .await
    }

    /// Channel-aware list entrypoint for authenticated transports. Public
    /// restrictions apply in SQL *before* keyset LIMIT/cursor computation.
    #[instrument(skip(self, security))]
    pub async fn list_posts_with_locale_fallback_on_channel(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: PostListQuery,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> BlogResult<PostListResponse> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogPosts, Action::List)?;
        let locale = query
            .locale
            .clone()
            .or_else(|| fallback_locale.map(str::to_string))
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

        let tag_filter = query.tag.clone();
        // Admin text filters are normalized once here: every later SQL builder
        // receives an already-trimmed, length-capped needle (or none at all).
        let text_filters =
            prepare_post_list_text_filters(&query, locale.as_str(), fallback_locale.as_deref())?;
        let mut select =
            blog_post::Entity::find().filter(blog_post::Column::TenantId.eq(tenant_id));

        if let Some(ref tag) = tag_filter {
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
                return Ok(PostListResponse::new(Vec::new(), None, query.per_page()));
            };
            select = apply_tag_filter(select, tenant_id, tag_id);
        }

        // One definition of the public corpus, shared with the public keyset list,
        // the comment target gate, the SEO scan and the Search projection: a post
        // is public when it is `Published` **and** carries its publication
        // timestamp. `published_at` is stamped by every path that enters the
        // published state, so a published row without it is damaged state, and a
        // caller without the authority to read non-public posts must not see it —
        // otherwise the customer-facing list would show a post that the public
        // list, the sitemap and the comments gate all refuse.
        let can_read_non_public = can_read_non_public_posts(&security);
        // An author with Own scope may list their own posts regardless of
        // publication status. Channel visibility still applies to public reads.
        let own_author_id = (matches!(
            security.get_scope(Resource::BlogPosts, Action::Read),
            PermissionScope::Own
        ))
        .then_some(security.user_id)
        .flatten();
        let can_read_own = own_author_id.is_some();
        if let Some(author_id) = own_author_id {
            select = select.filter(blog_post::Column::AuthorId.eq(author_id));
        }
        if let Some(status) = query.status {
            select = select.filter(blog_post::Column::Status.eq(status_to_storage(status)));
            if status == BlogPostStatus::Published && !can_read_non_public && !can_read_own {
                select = select.filter(blog_post::Column::PublishedAt.is_not_null());
            }
        } else if !can_read_non_public && !can_read_own {
            select = select
                .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
                .filter(blog_post::Column::PublishedAt.is_not_null());
        }
        if !can_read_non_public
            && !can_read_own
            && matches!(query.status, Some(status) if status != BlogPostStatus::Published)
        {
            return Ok(PostListResponse::new(Vec::new(), None, query.per_page()));
        }
        if !can_read_non_public && !can_read_own {
            if !self
                .channel_is_public_visible(tenant_id, channel_slug)
                .await?
            {
                return Ok(PostListResponse::new(Vec::new(), None, query.per_page()));
            }
            select = apply_public_post_channel_filter(select, tenant_id, channel_slug);
        }
        if let Some(author_id) = query.author_id {
            select = select.filter(blog_post::Column::AuthorId.eq(author_id));
        }
        if let Some(category_id) = query.category_id {
            select = select.filter(blog_post::Column::CategoryId.eq(category_id));
        }
        if let Some(ref needle) = text_filters.slug {
            select = apply_post_slug_filter(select, needle);
        }
        if let Some(ref needle) = text_filters.title {
            select = apply_post_title_filter(
                select,
                needle,
                &text_filters.title_locales,
                self.db.get_database_backend(),
            )?;
        }

        let (sort_by, sort_order) = query.sort();
        if let Some(raw) = query.after.as_deref() {
            let after = AdminPostCursor::decode(raw, sort_by, sort_order)?;
            select = apply_admin_post_keyset(select, after);
        }
        // Fetches one extra row to learn whether another page exists, so the list never counts rows.
        let per_page = u64::from(query.per_page());
        let select = apply_admin_post_order(select, sort_by, sort_order);
        let mut posts = select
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
            Some(
                AdminPostCursor {
                    sort_by,
                    sort_order,
                    value: admin_post_sort_value(last, sort_by),
                    id: last.id,
                }
                .encode(),
            )
        } else {
            None
        };
        let items = self
            .summarize_posts(
                tenant_id,
                posts,
                locale,
                fallback_locale,
                !can_read_non_public && !can_read_own,
                channel_slug,
            )
            .await?;

        Ok(PostListResponse::new(items, next_cursor, query.per_page()))
    }

    /// Public channel gate. Returns `false` when the channel is unknown, inactive,
    /// or does not enable Blog; the caller then returns an empty page.
    async fn channel_is_public_visible(
        &self,
        tenant_id: Uuid,
        channel_slug: Option<&str>,
    ) -> BlogResult<bool> {
        let Some(channel_slug) = normalize_public_channel_slug(channel_slug) else {
            return Ok(true);
        };
        self.channel_availability
            .by_slug(tenant_id, channel_slug)
            .await
            .map_err(BlogError::from)
    }

    /// Revalidate the exact published revisions after reading their dependent
    /// data. Otherwise an unpublish followed by a draft edit can mix a formerly
    /// public row with new private translations, tags or channel visibility.
    /// One bounded query covers a whole page; a changed row is not returned.
    pub(in crate::services::post) async fn current_public_post_versions(
        &self,
        tenant_id: Uuid,
        post_ids: &[Uuid],
        channel_slug: Option<&str>,
    ) -> BlogResult<HashMap<Uuid, i32>> {
        if post_ids.is_empty()
            || !self
                .channel_is_public_visible(tenant_id, channel_slug)
                .await?
        {
            return Ok(HashMap::new());
        }
        let select = blog_post::Entity::find()
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::Id.is_in(post_ids.iter().copied()))
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
            .filter(blog_post::Column::PublishedAt.is_not_null());
        let versions = apply_public_post_channel_filter(select, tenant_id, channel_slug)
            .select_only()
            .column(blog_post::Column::Id)
            .column(blog_post::Column::Version)
            .into_tuple::<(Uuid, i32)>()
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        Ok(versions.into_iter().collect())
    }

    /// Builds summaries for already-filtered posts: dependent data is loaded
    /// in batch for the page only. Public responses are revision-fenced after
    /// the dependent reads; the cursor still advances over the original window.
    async fn summarize_posts(
        &self,
        tenant_id: Uuid,
        mut posts: Vec<blog_post::Model>,
        locale: String,
        fallback_locale: Option<String>,
        public_only: bool,
        channel_slug: Option<&str>,
    ) -> BlogResult<Vec<PostSummary>> {
        let post_ids = posts.iter().map(|post| post.id).collect::<Vec<_>>();

        let translations_map = self.load_translations_map(tenant_id, &post_ids).await?;
        let channel_slugs_map = self.load_channel_slugs_map(tenant_id, &post_ids).await?;
        let tags_map = load_post_tags_map(
            &*self.taxonomy_port,
            &self.db,
            tenant_id,
            &post_ids,
            &locale,
            fallback_locale.as_deref(),
        )
        .await?;
        let category_ids = posts
            .iter()
            .filter_map(|post| post.category_id)
            .collect::<Vec<_>>();
        let category_names_map = self
            .load_category_names_map(
                tenant_id,
                &category_ids,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;

        if public_only {
            let versions = self
                .current_public_post_versions(tenant_id, &post_ids, channel_slug)
                .await?;
            posts.retain(|post| versions.get(&post.id) == Some(&post.version));
        }

        let items = posts
            .into_iter()
            .filter_map(|post| {
                Self::project_post_summary(
                    tenant_id,
                    post,
                    &translations_map,
                    &tags_map,
                    &channel_slugs_map,
                    &category_names_map,
                    &locale,
                    fallback_locale.as_deref(),
                )
            })
            .collect::<Vec<_>>();

        Ok(items)
    }

    /// Aggregate counters for the admin dashboard. The keyset list never counts
    /// rows, so this snapshot is the module's only COUNT surface. Authors with
    /// Own scope only count their own posts; every other caller needs the
    /// non-public read authority the listing itself relies on.
    #[instrument(skip(self, security))]
    pub async fn count_posts_by_status(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
    ) -> BlogResult<PostStatusCounts> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogPosts, Action::List)?;
        let can_read_non_public = can_read_non_public_posts(&security);
        let can_read_own = security.user_id.is_some()
            && matches!(
                security.get_scope(Resource::BlogPosts, Action::Read),
                PermissionScope::Own
            );
        if !can_read_non_public && !can_read_own {
            return Err(BlogError::forbidden(
                "Blog post statistics require blog_posts read authority",
            ));
        }
        let author_filter = if can_read_non_public {
            None
        } else {
            security.user_id
        };
        let mut counts = PostStatusCounts {
            total: 0,
            draft: 0,
            published: 0,
            archived: 0,
        };
        for status in [
            BlogPostStatus::Draft,
            BlogPostStatus::Published,
            BlogPostStatus::Archived,
        ] {
            let mut select = blog_post::Entity::find()
                .filter(blog_post::Column::TenantId.eq(tenant_id))
                .filter(blog_post::Column::Status.eq(status_to_storage(status)));
            if let Some(author_id) = author_filter {
                select = select.filter(blog_post::Column::AuthorId.eq(author_id));
            }
            let count = select.count(&self.db).await.map_err(BlogError::from)?;
            match status {
                BlogPostStatus::Draft => counts.draft = count,
                BlogPostStatus::Published => counts.published = count,
                BlogPostStatus::Archived => counts.archived = count,
            }
            counts.total = counts.total.saturating_add(count);
        }
        Ok(counts)
    }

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
        if !self.channel_is_public_visible(tenant_id, channel_slug).await? {
            return Ok(crate::PublicEditorialFeed::default());
        }
        let base = apply_public_post_channel_filter(published_listing(tenant_id), tenant_id, channel_slug);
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
                tenant_id, rows, locale.clone(), fallback_locale.clone(), true, channel_slug,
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
        let mut latest_query = (latest_selection != crate::PublicLatestSelection::Omit).then_some(base);
        if let Some(select) = latest_query.take() {
            let select = match latest_selection.category_id() {
                Some(id) => select.filter(blog_post::Column::CategoryId.eq(id)),
                None => select,
            };
            latest_query = match latest_selection.tag() {
                Some(tag) => resolve_tag_id_for_posts(
                    &*self.taxonomy_port, &self.db, tenant_id, tag, &locale, fallback_locale.as_deref(),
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
            let rows = order_published_post_scan(select).limit(limit).all(&self.db).await?;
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
            || !self.channel_is_public_visible(tenant_id, channel_slug).await?
        {
            return Ok(Vec::new());
        }

        let populated = apply_public_post_channel_filter(
            published_listing(tenant_id),
            tenant_id,
            channel_slug,
        )
        .filter(blog_post::Column::CategoryId.is_in(categories.iter().map(|entry| entry.id)))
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
        enforce_scope(&SecurityContext::public_read(), Resource::Tags, Action::List)?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if !self.taxonomy_port.is_available() {
            return Err(BlogError::TaxonomyUnavailable);
        }
        if !self.channel_is_public_visible(tenant_id, channel_slug).await? {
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
        let terms = self.taxonomy_port
            .load_tags_by_ids((&self.db).into(), tenant_id, &ids, &locale, fallback_locale.as_deref())
            .await?;
        ids.into_iter()
            .filter_map(|id| {
                let term = terms.get(&id)?;
                if term.scope_type == "module" && term.scope_value.as_deref() != Some("blog") {
                    return None;
                }
                Some(crate::services::tag::tag_effective_locale(term).map(|effective_locale| {
                    crate::BlogTagDirectoryEntry {
                        id,
                        name: term.name.clone(),
                        slug: term.slug.clone(),
                        effective_locale,
                    }
                }))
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
        if !self.channel_is_public_visible(tenant_id, channel_slug).await? {
            return Ok(Vec::new());
        }
        let select = apply_public_post_channel_filter(
            published_listing(tenant_id),
            tenant_id,
            channel_slug,
        );
        let posts = order_published_post_scan(select)
            .limit(RSS_WINDOW)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;
        self.summarize_posts(tenant_id, posts, locale, fallback_locale, true, channel_slug)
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

    /// Keyset scan of the published corpus ordered by `id`, for bulk and sitemap jobs.
    /// Callers loop until `next_after` is `None`; no row is counted.
    ///
    /// The scan returns the SEO projection ([`PublishedSeoPost`]) and not a
    /// [`PostSummary`]: a sitemap job walks the **whole** corpus, so every
    /// projection it does not consume (tag links, category names, channel
    /// allowlists, the article body of every translation) would be paid once per
    /// page. Translations are loaded for the page in one batch and only the
    /// fields the SEO mappers use are projected.
    ///
    /// Rows that cannot be projected are skipped with a warning instead of
    /// failing the page, matching the policy of the list read path: one damaged
    /// row must not blank the sitemap of the whole tenant. A skipped row still
    /// occupies its slot in the keyset window, so the cursor keeps advancing.
    #[instrument(skip(self))]
    pub async fn scan_published_posts(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        after: Option<Uuid>,
        per_page: u32,
    ) -> BlogResult<PublishedPostScanPage> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let per_page = u64::from(per_page.clamp(1, 100));

        let mut select = blog_post::Entity::find()
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)));
        if let Some(after) = after {
            select = select.filter(blog_post::Column::Id.gt(after));
        }
        let mut posts = select
            .order_by_asc(blog_post::Column::Id)
            .limit(per_page + 1)
            .all(&self.db)
            .await
            .map_err(BlogError::from)?;

        let has_next_page = posts.len() as u64 > per_page;
        posts.truncate(per_page as usize);
        let next_after = if has_next_page {
            Some(
                posts
                    .last()
                    .ok_or_else(|| {
                        BlogError::invariant("Keyset scan reported a next page without rows")
                    })?
                    .id,
            )
        } else {
            None
        };

        let post_ids = posts.iter().map(|post| post.id).collect::<Vec<_>>();
        let translations_map = self.load_translations_map(tenant_id, &post_ids).await?;
        let versions = published_post_source_stamps(&self.db, tenant_id, &post_ids).await?;

        let mut items = Vec::with_capacity(posts.len());
        for post in posts {
            if versions
                .get(&post.id)
                .is_none_or(|stamp| stamp.version != post.version)
            {
                continue;
            }
            // `published_at` is stamped by every path that enters the published
            // state and is never reset, so a published row without it can only
            // be pre-existing corruption. Such a row has no publication date to
            // report (sitemap `lastmod`, structured data), so it is skipped
            // rather than published with an empty date.
            if post.published_at.is_none() {
                tracing::warn!(
                    tenant_id = %tenant_id,
                    post_id = %post.id,
                    "Skipping published Blog post without a publication timestamp in SEO scan"
                );
                continue;
            }
            let translations = translations_map.get(&post.id).cloned().unwrap_or_default();
            if translations.is_empty() {
                tracing::warn!(
                    tenant_id = %tenant_id,
                    post_id = %post.id,
                    "Skipping Blog post without localized records in SEO scan"
                );
                continue;
            }
            let resolved =
                resolve_translation_record(&translations, &locale, fallback_locale.as_deref());
            let Some(translation) = resolved.translation else {
                tracing::warn!(
                    tenant_id = %tenant_id,
                    post_id = %post.id,
                    "Skipping Blog post whose locale resolver returned no translation in SEO scan"
                );
                continue;
            };

            items.push(PublishedSeoPost {
                id: post.id,
                slug: post.slug.clone(),
                title: translation.title.clone(),
                featured_image_url: post.featured_image_url.clone(),
                effective_locale: resolved.effective_locale,
                available_locales: available_locales_from(&translations, |item| {
                    item.locale.as_str()
                }),
            });
        }

        Ok(PublishedPostScanPage { items, next_after })
    }

    pub(super) async fn load_category_names_map(
        &self,
        tenant_id: Uuid,
        category_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> BlogResult<HashMap<Uuid, String>> {
        crate::services::category::name_projection::load_category_names_map(
            &*self.taxonomy_port,
            &self.db,
            tenant_id,
            category_ids,
            locale,
            fallback_locale,
        )
        .await
    }

    pub(super) async fn build_post_response(
        &self,
        post: blog_post::Model,
        translations: Vec<blog_post_translation::Model>,
        channel_slugs: Vec<String>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> BlogResult<PostResponse> {
        let tags_map = load_post_tags_map(
            &*self.taxonomy_port,
            &self.db,
            post.tenant_id,
            &[post.id],
            locale,
            fallback_locale,
        )
        .await?;
        let category_name = if let Some(category_id) = post.category_id {
            self.load_category_names_map(post.tenant_id, &[category_id], locale, fallback_locale)
                .await?
                .get(&category_id)
                .cloned()
        } else {
            None
        };
        if translations.is_empty() {
            return Err(BlogError::invariant(format!(
                "Blog post {} has no localized records",
                post.id
            )));
        }
        let resolved = resolve_translation_record(&translations, locale, fallback_locale);
        let translation = resolved.translation.ok_or_else(|| {
            BlogError::invariant(format!(
                "Blog post {} locale resolver returned no translation from a non-empty set",
                post.id
            ))
        })?;
        let (content, content_plain_text) = project_stored_article(&translation.body)?;

        Ok(PostResponse {
            id: post.id,
            tenant_id: post.tenant_id,
            author_id: post.author_id,
            title: translation.title.clone(),
            slug: post.slug,
            requested_locale: locale.to_string(),
            locale: locale.to_string(),
            effective_locale: resolved.effective_locale,
            available_locales: available_locales_from(&translations, |item| item.locale.as_str()),
            content,
            content_plain_text,
            excerpt: translation.excerpt.clone(),
            status: storage_to_status(&post.status)?,
            category_id: post.category_id,
            category_name,
            tags: tags_map.get(&post.id).cloned().unwrap_or_default(),
            featured_image_url: post.featured_image_url,
            seo_title: translation.seo_title.clone(),
            seo_description: translation.seo_description.clone(),
            channel_slugs,
            metadata: scrub_reserved_metadata(post.metadata),
            comment_count: post.comment_count as i64,
            created_at: post.created_at.into(),
            updated_at: post.updated_at.into(),
            published_at: post.published_at.map(Into::into),
            scheduled_at: post.scheduled_at.map(Into::into),
            is_pinned: post.is_pinned,
            pinned_at: post.pinned_at.map(Into::into),
            version: post.version,
        })
    }

    /// Projects one post row plus its batch-loaded dependants into a
    /// [`PostSummary`].
    ///
    /// Both list read paths (`list_posts` and the public `summarize_posts`) use
    /// this one projection: a field added to `PostSummary` must be added here
    /// once, so an admin list and a public list of the same post cannot drift
    /// apart.
    ///
    /// Returns `None` for a row that cannot be projected (invalid version,
    /// missing translations, a locale that resolves to nothing, an unknown
    /// persisted status). The caller skips it and the warning names the row:
    /// one damaged row must not fail the page for every reader, while the write
    /// path still rejects creating such rows.
    fn project_post_summary(
        tenant_id: Uuid,
        post: blog_post::Model,
        translations_map: &HashMap<Uuid, Vec<blog_post_translation::Model>>,
        tags_map: &HashMap<Uuid, Vec<String>>,
        channel_slugs_map: &HashMap<Uuid, Vec<String>>,
        category_names_map: &HashMap<Uuid, String>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Option<PostSummary> {
        if let Err(error) = Self::validate_persisted_version(&post) {
            tracing::warn!(
                tenant_id = %tenant_id,
                post_id = %post.id,
                version = post.version,
                %error,
                "Skipping Blog post with an invalid persisted version in post list"
            );
            return None;
        }
        let translations = translations_map.get(&post.id).cloned().unwrap_or_default();
        if translations.is_empty() {
            tracing::warn!(
                tenant_id = %tenant_id,
                post_id = %post.id,
                "Skipping Blog post without localized records in post list"
            );
            return None;
        }
        let resolved = resolve_translation_record(&translations, locale, fallback_locale);
        let Some(translation) = resolved.translation else {
            tracing::warn!(
                tenant_id = %tenant_id,
                post_id = %post.id,
                "Skipping Blog post whose locale resolver returned no translation in post list"
            );
            return None;
        };
        let Ok(status) = storage_to_status(&post.status) else {
            tracing::warn!(
                tenant_id = %tenant_id,
                post_id = %post.id,
                status = %post.status,
                "Skipping Blog post with an unknown persisted status in post list"
            );
            return None;
        };

        Some(PostSummary {
            id: post.id,
            title: translation.title.clone(),
            slug: post.slug.clone(),
            locale: locale.to_string(),
            effective_locale: resolved.effective_locale,
            available_locales: available_locales_from(&translations, |item| item.locale.as_str()),
            excerpt: translation.excerpt.clone(),
            status,
            author_id: post.author_id,
            author_name: None,
            category_id: post.category_id,
            category_name: post
                .category_id
                .and_then(|category_id| category_names_map.get(&category_id).cloned()),
            tags: tags_map.get(&post.id).cloned().unwrap_or_default(),
            featured_image_url: post.featured_image_url.clone(),
            channel_slugs: channel_slugs_map.get(&post.id).cloned().unwrap_or_default(),
            comment_count: post.comment_count as i64,
            published_at: post.published_at.map(Into::into),
            scheduled_at: post.scheduled_at.map(Into::into),
            is_pinned: post.is_pinned,
            pinned_at: post.pinned_at.map(Into::into),
            created_at: post.created_at.into(),
        })
    }
}

/// Shared candidate set for reader-facing lists. Exclude untranslated rows
/// before applying limits so they do not consume a public result slot.
fn published_listing(tenant_id: Uuid) -> Select<blog_post::Entity> {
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
