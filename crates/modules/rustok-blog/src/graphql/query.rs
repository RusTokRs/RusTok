use async_graphql::{Context, ErrorExtensions, Object, Result};
use rustok_api::{
    Action, AuthContext, RequestContext, Resource, TenantContext,
    graphql::{GraphQLError, require_module_enabled, resolve_graphql_locale},
};
use rustok_blog_ports::{BlogPublishedPostReadPort, ReadBlogPublishedPost};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{PermissionScope, SecurityContext};
use rustok_profiles_ports::{GqlProfileSummary, ProfileSummaryAudience};
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use uuid::Uuid;

use crate::BlogError;
use crate::services::{can_read_non_public_posts, is_post_visible_for_channel};

use super::runtime_data::BlogGraphqlRuntimeData;
use super::types::*;

const MODULE_SLUG: &str = "blog";
mod widgets;

#[derive(Default)]
pub struct BlogQuery;

#[Object]
impl BlogQuery {
    async fn blog_widget_catalog(
        &self,
        ctx: &Context<'_>,
    ) -> Result<async_graphql::Json<crate::BlogWidgetCatalog>> {
        widgets::catalog(ctx).await
    }

    async fn validate_blog_widget(
        &self,
        ctx: &Context<'_>,
        widget_type: String,
        props: async_graphql::Json<serde_json::Value>,
    ) -> Result<async_graphql::Json<crate::BlogWidgetValidation>> {
        widgets::validate(ctx, widget_type, props.0).await
    }

    async fn preview_blog_widget(
        &self,
        ctx: &Context<'_>,
        widget_type: String,
        props: async_graphql::Json<serde_json::Value>,
    ) -> Result<async_graphql::Json<crate::BlogWidgetPreview>> {
        widgets::preview(ctx, widget_type, props.0).await
    }
    async fn post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPost>> {
        if id.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Post ID must not be nil",
                ),
            );
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let post = match service
            .get_post_with_locale_fallback_on_channel(
                tenant_id,
                request_security_context(ctx),
                id,
                &locale,
                Some(tenant.default_locale.as_str()),
                public_channel_slug(ctx).as_deref(),
            )
            .await
        {
            Ok(post) => post,
            Err(BlogError::PostNotFound(_))
            | Err(BlogError::Content(rustok_content::ContentError::NodeNotFound(_))) => {
                return Ok(None);
            }
            // A caller who may not read the post must not learn that it exists:
            // "forbidden" and "not found" answer identically, for anonymous and
            // authenticated callers alike. The alternative (403 for an existing
            // draft, `null` for a missing id) is an existence oracle.
            Err(BlogError::Forbidden(_)) => return Ok(None),
            Err(err) => return Err(crate::error::public::to_graphql_error(err)),
        };

        if !is_post_readable_for_request(ctx, &post) {
            return Ok(None);
        }

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            [Some(post.author_id)],
            locale.as_str(),
            tenant.default_locale.as_str(),
        )
        .await?;

        let author_profile = author_profiles.get(&post.author_id).cloned();
        Ok(Some(map_post(post, author_profile)))
    }

    async fn post_by_slug(
        &self,
        ctx: &Context<'_>,
        slug: String,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPost>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = request_security_context(ctx);
        let scope = security.get_scope(Resource::BlogPosts, Action::Read);
        if scope == PermissionScope::None {
            return Ok(None);
        }
        let post = if scope == PermissionScope::Own || can_read_non_public_posts(&security) {
            match service
                .get_post_by_slug_on_channel(
                    tenant_id,
                    security,
                    &locale,
                    &slug,
                    Some(tenant.default_locale.as_str()),
                    public_channel_slug(ctx).as_deref(),
                )
                .await
            {
                Ok(post) => post.map(GqlPost::from),
                Err(BlogError::PostNotFound(_) | BlogError::Forbidden(_))
                | Err(BlogError::Content(rustok_content::ContentError::NodeNotFound(_))) => None,
                Err(error) => return Err(crate::error::public::to_graphql_error(error)),
            }
        } else {
            let context = crate::published_post_read_context(
                tenant_id,
                &locale,
                ctx.data_opt::<RequestContext>(),
            )
            .map_err(crate::error::public::port_to_graphql_error)?;
            service
                .read_published_post(
                    context,
                    ReadBlogPublishedPost {
                        slug,
                        fallback_locale: Some(tenant.default_locale.clone()),
                    },
                )
                .await
                .map_err(crate::error::public::port_to_graphql_error)?
                .map(GqlPost::from)
        };

        if let Some(mut post) = post {
            let author_profiles = load_author_profiles_map(
                ctx,
                tenant_id,
                [post.author_id],
                locale.as_str(),
                tenant.default_locale.as_str(),
            )
            .await?;

            post.author_profile = post
                .author_id
                .and_then(|id| author_profiles.get(&id).cloned());
            return Ok(Some(post));
        }

        Ok(None)
    }

    async fn posts(
        &self,
        ctx: &Context<'_>,
        filter: Option<PostsFilter>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPostList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;

        let filter = filter.unwrap_or(PostsFilter {
            status: None,
            category_id: None,
            tag: None,
            author_id: None,
            locale: None,
            slug: None,
            title: None,
            after: None,
            per_page: Some(20),
            sort_by: None,
            sort_order: None,
        });

        if is_public_request(ctx) {
            return Err(async_graphql::Error::new(
                "Public blog listings use publicBlogPosts with cursor pagination",
            ));
        }

        let requested_limit = filter.per_page;
        let locale = resolve_graphql_locale(ctx, filter.locale.as_deref());
        let effective_limit = filter.per_page.unwrap_or(20).clamp(1, 100);

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let list_started_at = Instant::now();
        let result = service
            .list_posts_with_locale_fallback_on_channel(
                tenant_id,
                request_security_context(ctx),
                crate::PostListQuery {
                    status: filter.status.map(Into::into),
                    category_id: filter.category_id,
                    tag: filter.tag.clone(),
                    author_id: filter.author_id,
                    slug: filter.slug.clone(),
                    title: filter.title.clone(),
                    locale: Some(locale.clone()),
                    after: filter.after.clone(),
                    // The clamped limit is the executed limit: the reported
                    // budget metric and the query must not disagree.
                    per_page: Some(effective_limit as u32),
                    sort_by: Some(filter.sort_by.map(Into::into).unwrap_or_default()),
                    sort_order: Some(filter.sort_order.map(Into::into).unwrap_or_default()),
                },
                Some(tenant.default_locale.as_str()),
                public_channel_slug(ctx).as_deref(),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;
        metrics::record_read_path_query(
            "graphql",
            "blog.posts",
            "service_list",
            list_started_at.elapsed().as_secs_f64(),
            result.items.len() as u64,
        );

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            result.items.iter().map(|item| Some(item.author_id)),
            locale.as_str(),
            tenant.default_locale.as_str(),
        )
        .await?;
        let items = result
            .items
            .into_iter()
            .map(|item| {
                let author_profile = author_profiles.get(&item.author_id).cloned();
                map_post_list_item(item, author_profile)
            })
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "blog.posts",
            requested_limit,
            effective_limit,
            items.len(),
        );

        Ok(GqlPostList {
            items,
            next_cursor: result.next_cursor,
        })
    }

    /// Aggregate post counters for admin dashboards. The keyset listing never
    /// counts rows, so this is the module's only COUNT surface. Authors with
    /// Own scope see counters for their own posts only.
    async fn blog_stats(&self, ctx: &Context<'_>, tenant_id: Uuid) -> Result<GqlBlogStats> {
        let tenant = ctx.data::<TenantContext>()?;
        let auth = ctx
            .data_opt::<AuthContext>()
            .ok_or_else(async_graphql::FieldError::unauthenticated)?;
        let tenant_id = query_tenant_id(ctx, tenant, Some(tenant_id))?;
        if auth.user_id.is_nil()
            || !rustok_api::has_any_effective_permission(
                &auth.permissions,
                &[rustok_api::Permission::BLOG_POSTS_READ],
            )
        {
            return Err(async_graphql::FieldError::permission_denied(
                "Permission denied: blog_posts:read required",
            ));
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let stats_started_at = Instant::now();
        let counts = service
            .count_posts_by_status(tenant_id, security_context_from_auth(auth))
            .await
            .map_err(crate::error::public::to_graphql_error)?;
        metrics::record_read_path_query(
            "graphql",
            "blog.blog_stats",
            "service_count",
            stats_started_at.elapsed().as_secs_f64(),
            counts.total,
        );
        Ok(GqlBlogStats {
            total: counts.total,
            draft: counts.draft,
            published: counts.published,
            archived: counts.archived,
        })
    }

    /// Public published-post list with keyset pagination. Returns no total count.
    async fn public_blog_posts(
        &self,
        ctx: &Context<'_>,
        filter: Option<PublicPostsFilter>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPublicPostList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;

        let filter = filter.unwrap_or_default();
        let locale = resolve_graphql_locale(ctx, filter.locale.as_deref());
        let after = filter
            .after
            .as_deref()
            .map(crate::PublishedPostCursor::decode)
            .transpose()
            .map_err(crate::error::public::to_graphql_error)?;
        let query = crate::PublicPostsPageQuery {
            category_id: filter.category_id,
            tag: filter.tag,
            author_id: filter.author_id,
            locale: Some(locale.clone()),
            // `u64 as u32` would wrap a large page size to a small one
            // (`2^32` becomes `0`, i.e. one row) instead of clamping it.
            per_page: filter
                .per_page
                .map(|value| u32::try_from(value).unwrap_or(u32::MAX)),
            after,
        };

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let page = service
            .list_public_visible_keyset(
                tenant_id,
                query,
                Some(tenant.default_locale.as_str()),
                public_channel_slug(ctx).as_deref(),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            page.items.iter().map(|item| Some(item.author_id)),
            locale.as_str(),
            tenant.default_locale.as_str(),
        )
        .await?;
        let items = page
            .items
            .into_iter()
            .map(|item| {
                let author_profile = author_profiles.get(&item.author_id).cloned();
                map_post_list_item(item, author_profile)
            })
            .collect::<Vec<_>>();

        Ok(GqlPublicPostList {
            items,
            next_cursor: page.next_cursor.map(|cursor| cursor.encode()),
        })
    }

    async fn blog_category(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlBlogCategory>> {
        if id.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Category ID must not be nil",
                ),
            );
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service =
            BlogGraphqlRuntimeData::attached(ctx).category_service(db.clone(), event_bus.clone());
        let category = service
            .get(tenant_id, request_security_context(ctx), id, &locale)
            .await;

        match category {
            Ok(cat) => Ok(Some(cat.into())),
            Err(BlogError::CategoryNotFound(_)) => Ok(None),
            Err(BlogError::Forbidden(_)) if is_public_request(ctx) => Ok(None),
            Err(err) => Err(crate::error::public::to_graphql_error(err)),
        }
    }

    async fn blog_categories(
        &self,
        ctx: &Context<'_>,
        filter: Option<BlogCategoriesFilter>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBlogCategoryList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;

        let filter = filter.unwrap_or_default();
        let locale = resolve_graphql_locale(ctx, filter.locale.as_deref());
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(100).clamp(1, 100);

        let service =
            BlogGraphqlRuntimeData::attached(ctx).category_service(db.clone(), event_bus.clone());
        let (items, total) = service
            .list(
                tenant_id,
                request_security_context(ctx),
                crate::dto::ListCategoriesFilter {
                    locale: Some(locale),
                    page,
                    per_page,
                },
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(GqlBlogCategoryList {
            items: items.into_iter().map(Into::into).collect(),
            total,
        })
    }

    /// The localized public RSS window, ordered by first publication, not pin rank.
    async fn storefront_blog_rss_posts(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlPostListItem>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;
        if !tenant.is_active {
            return Err(crate::error::public::to_graphql_error(BlogError::forbidden(
                "Blog tenant is not active",
            )));
        }
        let runtime = BlogGraphqlRuntimeData::attached(ctx);
        require_channel_binding(
            runtime.channel_availability(), tenant_id, ctx.data_opt::<RequestContext>(),
        )
        .await?;
        let service = runtime.post_service(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<TransactionalEventBus>()?.clone(),
        );
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        service
            .list_public_feed_posts(
                tenant_id,
                &locale,
                Some(tenant.default_locale.as_str()),
                public_channel_slug(ctx).as_deref(),
            )
            .await
            .map(|items| items.into_iter().map(Into::into).collect())
            .map_err(crate::error::public::to_graphql_error)
    }

    /// Bounded homepage selection; never reads the editor preview or draft posts.
    /// A manual slug wins; omit both feature inputs to skip the featured card.
    async fn storefront_blog_editorial_feed(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        featured_pinned_only: Option<bool>,
        featured_slug: Option<String>,
        include_latest: bool,
        latest_category_id: Option<String>,
        latest_tag: Option<String>,
    ) -> Result<GqlPublicEditorialFeed> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, None)?;
        if !tenant.is_active {
            return Err(crate::error::public::to_graphql_error(BlogError::forbidden(
                "Blog tenant is not active",
            )));
        }
        let runtime = BlogGraphqlRuntimeData::attached(ctx);
        require_channel_binding(runtime.channel_availability(), tenant_id, ctx.data_opt::<RequestContext>()).await?;
        let service = runtime.post_service(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<TransactionalEventBus>()?.clone(),
        );
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let feed = service
            .public_editorial_feed(
                tenant_id,
                &locale,
                Some(tenant.default_locale.as_str()),
                public_channel_slug(ctx).as_deref(),
                crate::PublicFeaturedSelection::from_settings(featured_pinned_only, featured_slug.as_deref()),
                crate::PublicLatestSelection::from_filters(
                    include_latest, latest_category_id.as_deref(), latest_tag.as_deref(),
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;
        let authors = crate::read_public_editorial_authors(
            runtime.profile_summary_reader().map(|reader| reader.as_ref()),
            tenant_id,
            feed.featured.iter().chain(&feed.latest).map(|post| post.author_id),
            &locale,
            &tenant.default_locale,
        )
        .await;
        let map_card = |post: crate::PostSummary| {
            let profile = authors.get(&post.author_id).cloned().map(Into::into);
            map_post_list_item(post, profile)
        };
        Ok(GqlPublicEditorialFeed {
            featured: feed.featured.map(&map_card),
            latest: feed.latest.into_iter().map(map_card).collect(),
        })
    }

    /// Public, tenant- and channel-bound navigation; never exposes Category settings.
    async fn storefront_blog_category_directory(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        root_only: Option<bool>,
        published_only: Option<bool>,
    ) -> Result<Vec<GqlBlogCategoryDirectoryEntry>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, None)?;
        if !tenant.is_active {
            return Err(crate::error::public::to_graphql_error(BlogError::forbidden("Blog tenant is not active")));
        }
        let runtime = BlogGraphqlRuntimeData::attached(ctx);
        require_channel_binding(runtime.channel_availability(), tenant_id, ctx.data_opt::<RequestContext>()).await?;
        let service = runtime.category_service(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<TransactionalEventBus>()?.clone(),
        );
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let mut rows = service
            .public_directory(tenant_id, &locale, root_only.unwrap_or(false))
            .await
            .map_err(crate::error::public::to_graphql_error)?;
        if published_only.unwrap_or(false) && !rows.is_empty() {
            let posts = runtime.post_service(
                ctx.data::<DatabaseConnection>()?.clone(),
                ctx.data::<TransactionalEventBus>()?.clone(),
            );
            rows = posts
                .filter_public_directory_by_articles(tenant_id, public_channel_slug(ctx).as_deref(), rows)
                .await
                .map_err(crate::error::public::to_graphql_error)?;
        }
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// A bounded public navigation projection for the current storefront channel.
    async fn storefront_blog_tag_directory(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<Vec<GqlBlogTagDirectoryEntry>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, None)?;
        if !tenant.is_active {
            return Err(crate::error::public::to_graphql_error(BlogError::forbidden(
                "Blog tenant is not active",
            )));
        }
        let runtime = BlogGraphqlRuntimeData::attached(ctx);
        require_channel_binding(
            runtime.channel_availability(), tenant_id, ctx.data_opt::<RequestContext>(),
        )
        .await?;
        let service = runtime.post_service(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<TransactionalEventBus>()?.clone(),
        );
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        service
            .public_tag_directory(
                tenant_id, &locale, Some(tenant.default_locale.as_str()), public_channel_slug(ctx).as_deref(),
            )
            .await
            .map(|rows| rows.into_iter().map(Into::into).collect())
            .map_err(crate::error::public::to_graphql_error)
    }

    async fn blog_tags(
        &self,
        ctx: &Context<'_>,
        filter: Option<BlogTagsFilter>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBlogTagList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_blog_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(ctx, tenant, tenant_id)?;

        let filter = filter.unwrap_or_default();
        let locale = resolve_graphql_locale(ctx, filter.locale.as_deref());
        let page = filter.page.unwrap_or(1).max(1);
        let per_page = filter.per_page.unwrap_or(50).clamp(1, 100);

        let service = BlogGraphqlRuntimeData::attached(ctx)
            .tag_service(db.clone(), ctx.data::<TransactionalEventBus>()?.clone());
        let (items, total) = service
            .list_tags(
                tenant_id,
                request_security_context(ctx),
                crate::dto::ListTagsFilter {
                    locale: Some(locale),
                    page,
                    per_page,
                },
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(GqlBlogTagList {
            items: items.into_iter().map(Into::into).collect(),
            total,
        })
    }

    async fn post_by_preview_token(
        &self,
        ctx: &Context<'_>,
        token: String,
        locale: Option<String>,
    ) -> Result<Option<GqlPost>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let tenant_id = query_tenant_id(ctx, tenant, None)?;
        let service = BlogGraphqlRuntimeData::attached(ctx)
            .preview_token_service(db.clone(), event_bus.clone());
        let post = service
            .get_post_by_token_for_tenant(
                tenant_id,
                &token,
                &locale,
                Some(tenant.default_locale.as_str()),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        match post {
            Some(post) => Ok(Some(map_post(post, None))),
            None => Ok(None),
        }
    }
}

fn query_tenant_id(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    requested: Option<Uuid>,
) -> Result<Uuid> {
    if tenant.id.is_nil() {
        return Err(
            <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                "Tenant ID must not be nil",
            ),
        );
    }
    if let Some(requested) = requested {
        if requested.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Requested tenant ID must not be nil",
                ),
            );
        }
        if requested != tenant.id {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::permission_denied(
                    "Blog queries must use the current tenant",
                ),
            );
        }
    }
    if let Some(auth) = ctx.data_opt::<AuthContext>() {
        if auth.tenant_id.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Authenticated tenant ID must not be nil",
                ),
            );
        }
        if auth.tenant_id != tenant.id {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::permission_denied(
                    "Authenticated actor is not bound to the current tenant",
                ),
            );
        }
    }
    Ok(tenant.id)
}

fn request_security_context(ctx: &Context<'_>) -> SecurityContext {
    ctx.data_opt::<AuthContext>()
        .map(security_context_from_auth)
        .unwrap_or_else(SecurityContext::public_read)
}

fn security_context_from_auth(auth: &AuthContext) -> SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn is_public_request(ctx: &Context<'_>) -> bool {
    ctx.data_opt::<AuthContext>().is_none()
}

pub(super) fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request_context| request_context.channel_slug.clone())
        .map(|slug| slug.trim().to_ascii_lowercase())
        .filter(|slug| !slug.is_empty())
}

/// Whether this request may read the post.
///
/// Visibility is a property of the caller's authority, not of whether a token
/// was presented: a reader without tenant-wide `blog_posts:read` sees exactly
/// the public view (published and visible in the current channel), while an
/// authorized editor sees the post regardless of status and channel. Treating
/// "authenticated" as "may read non-public posts" gave every signed-in
/// customer a different view of the same post than an anonymous reader.
fn is_post_readable_for_request(ctx: &Context<'_>, post: &crate::PostResponse) -> bool {
    let security = request_security_context(ctx);
    let is_author = security
        .user_id
        .map(|u| u == post.author_id)
        .unwrap_or(false);
    let can_read_own = is_author
        && matches!(
            security.get_scope(Resource::BlogPosts, Action::Read),
            rustok_core::PermissionScope::Own
        );
    post_is_readable(
        &security,
        post.status,
        post.channel_slugs.as_slice(),
        public_channel_slug(ctx).as_deref(),
        can_read_own,
    )
}

/// The read policy itself, independent of the GraphQL request plumbing.
///
/// See [`is_post_readable_for_request`]: authority decides whether non-public
/// state is visible, and the channel allowlist applies to the public view
/// whether or not a token was presented.
pub(super) fn post_is_readable(
    security: &SecurityContext,
    status: crate::BlogPostStatus,
    channel_slugs: &[String],
    channel_slug: Option<&str>,
    can_read_own: bool,
) -> bool {
    if can_read_non_public_posts(security) {
        return true;
    }
    // An author with Own scope may read their own post regardless of
    // publication status; channel visibility still applies.
    if can_read_own && is_post_visible_for_channel(channel_slugs, channel_slug) {
        return true;
    }
    status == crate::BlogPostStatus::Published
        && is_post_visible_for_channel(channel_slugs, channel_slug)
}

fn map_post(post: crate::PostResponse, author_profile: Option<GqlProfileSummary>) -> GqlPost {
    let mut gql: GqlPost = post.into();
    gql.author_profile = author_profile;
    gql
}

fn map_post_list_item(
    item: crate::PostSummary,
    author_profile: Option<GqlProfileSummary>,
) -> GqlPostListItem {
    let mut gql: GqlPostListItem = item.into();
    gql.author_profile = author_profile;
    gql
}

async fn load_author_profiles_map<I>(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    author_ids: I,
    requested_locale: &str,
    tenant_default_locale: &str,
) -> Result<HashMap<Uuid, GqlProfileSummary>>
where
    I: IntoIterator<Item = Option<Uuid>>,
{
    let user_ids = author_ids
        .into_iter()
        .flatten()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let Some(runtime_data) = ctx.data_opt::<BlogGraphqlRuntimeData>() else {
        tracing::warn!(
            tenant_id = %tenant_id,
            author_count = user_ids.len(),
            "Blog author profile enrichment runtime data is unavailable; returning posts without profile presentation"
        );
        return Ok(HashMap::new());
    };
    let Some(reader) = runtime_data.profile_summary_reader() else {
        tracing::warn!(
            tenant_id = %tenant_id,
            author_count = user_ids.len(),
            "Blog author profile provider is unavailable; returning posts without profile presentation"
        );
        return Ok(HashMap::new());
    };

    let audience = ctx
        .data_opt::<ProfileSummaryAudience>()
        .copied()
        .unwrap_or(ProfileSummaryAudience::Anonymous);

    let profiles = match reader
        .find_profile_summaries(
            tenant_id,
            &user_ids,
            Some(requested_locale),
            Some(tenant_default_locale),
            audience,
        )
        .await
    {
        Ok(profiles) => profiles,
        Err(error) => {
            tracing::warn!(
                tenant_id = %tenant_id,
                author_count = user_ids.len(),
                error_code = error.code(),
                "Blog author profile provider is unavailable; returning posts without profile presentation"
            );
            return Ok(HashMap::new());
        }
    };

    Ok(profiles
        .into_iter()
        .map(|(user_id, summary)| (user_id, summary.into()))
        .collect())
}

async fn require_public_blog_channel_enabled(ctx: &Context<'_>) -> Result<()> {
    let tenant = ctx.data::<TenantContext>()?;
    ensure_public_blog_channel_enabled(
        BlogGraphqlRuntimeData::attached(ctx).channel_availability(),
        tenant.id,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<AuthContext>().is_some(),
    )
    .await
}

pub(super) async fn ensure_authenticated_blog_channel_enabled(
    channel: &crate::BlogChannelAvailability,
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
) -> Result<()> {
    let Some(request_context) = request_context else {
        return Err(
            <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::internal_error(
                "Blog comment creation requires current channel context",
            ),
        );
    };
    if request_context.channel_id.is_none() {
        return Err(
            <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::internal_error(
                "Blog comment creation requires current channel",
            ),
        );
    }

    require_channel_binding(channel, tenant_id, Some(request_context)).await
}

pub(super) async fn ensure_public_blog_channel_enabled(
    channel: &crate::BlogChannelAvailability,
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
    is_authenticated: bool,
) -> Result<()> {
    if is_authenticated {
        return Ok(());
    }

    require_channel_binding(channel, tenant_id, request_context).await
}

async fn require_channel_binding(
    channel: &crate::BlogChannelAvailability,
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
) -> Result<()> {
    let enabled = channel
        .for_request(tenant_id, request_context)
        .await
        .map_err(|_| {
            <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::internal_error(
                "Unable to verify Blog channel availability",
            )
        })?;

    if enabled != Some(false) {
        return Ok(());
    }

    Err(
        async_graphql::Error::new("Blog is not available for the current channel")
            .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED")),
    )
}

#[cfg(test)]
mod tests;
