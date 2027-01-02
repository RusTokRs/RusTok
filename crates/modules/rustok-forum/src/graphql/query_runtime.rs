use async_graphql::{Context, Object, Result};
use rustok_api::Permission;
use rustok_api::{
    AuthContext, RequestContext,
    graphql::{PaginationInput, require_module_enabled, resolve_graphql_locale},
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_profiles_ports::GqlProfileSummary;
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use std::time::Instant;
use uuid::Uuid;

use crate::{
    CategoryListItem, CategoryResponse, CategoryTreeQuery, ForumCategoryReadOperation,
    ForumCategoryReadTransport, ForumError, ForumReplyReadOperation, ForumReplyReadTransport,
    ForumTopicReadOperation, ForumTopicReadTransport, ForumWidgetCatalogResponse,
    ForumWidgetContractService, MAX_FORUM_CATEGORY_TREE_NODES, ReplyResponse, ReplyStatus,
    TopicListItem, TopicResponse, UserStatsService, category_read_audience_port_context,
    reply_read_audience_port_context, topic_read_audience_port_context,
};

use super::{
    ForumGraphqlRuntimeData, ForumReplyPage, ForumTopicPage, GqlForumCategoryTree, types::*,
};

use super::author_profiles::load_author_profiles_map;

const MODULE_SLUG: &str = "forum";
const PUBLIC_REPLY_STATUSES: [ReplyStatus; 1] = [ReplyStatus::Approved];

#[derive(Default)]
pub struct ForumContentQuery;

#[Object]
impl ForumContentQuery {
    async fn forum_categories(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        #[graphql(default)] pagination: PaginationInput,
    ) -> Result<ForumCategoryConnection> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_CATEGORIES_LIST],
            "Permission denied: forum_categories:list required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let requested_limit = pagination.requested_limit();
        let (offset, limit) =
            super::error_extension::normalize_page_backed_pagination(&pagination)?;
        let page_number = (offset / limit + 1) as u64;
        let per_page = limit as u64;
        let audience_context = category_read_audience_port_context(
            ForumCategoryReadTransport::Graphql,
            ForumCategoryReadOperation::CategoryList,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let runtime = forum_runtime(ctx);

        let started_at = Instant::now();
        let page = runtime
            .category_audience_read_service(db.clone())
            .list_authenticated_owner_visible_with_audience_context(
                storage,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                audience_context,
                page_number,
                per_page,
                Some(default_locale),
            )
            .await?;
        metrics::record_read_path_query(
            "graphql",
            "forum.categories",
            "exact_category_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.total,
        );

        let items = page
            .items
            .into_iter()
            .map(map_category_list_item)
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.categories",
            Some(requested_limit),
            per_page,
            items.len(),
        );

        Ok(ForumCategoryConnection::new(
            items,
            page.total as i64,
            offset,
            limit,
        ))
    }

    async fn forum_topics(
        &self,
        ctx: &Context<'_>,
        category_id: Option<Uuid>,
        locale: Option<String>,
        after: Option<String>,
        per_page: Option<i32>,
        search: Option<String>,
        order: Option<crate::ForumTopicListOrder>,
        #[graphql(default)] solved_only: bool,
        tag_id: Option<Uuid>,
    ) -> Result<ForumTopicPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_LIST],
            "Permission denied: forum_topics:list required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => {
                forum_runtime(ctx)
                    .default_topics_per_page(tenant_id)
                    .await?
            }
        };
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let order = match order {
            Some(order) => order,
            None => forum_runtime(ctx).default_topic_order(tenant_id).await?,
        };
        let filter = crate::ListTopicsFilter {
            search,
            order,
            solved_only,
            tag_id,
            category_id,
            status: None,
            locale: Some(locale.clone()),
            after,
            per_page,
        };
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::TopicList,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let audience_service = super::forum_graphql_runtime(ctx)
            .topic_audience_list_service(db.clone(), event_bus.clone());

        let started_at = Instant::now();
        let page = audience_service
            .list_authenticated_owner_visible_with_audience_context(
                storage,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                audience_context,
                filter,
                Some(default_locale),
            )
            .await?;
        metrics::record_read_path_query(
            "graphql",
            "forum.topics",
            "service_list",
            started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );

        let next_cursor = page.next_cursor;
        let topics = page.items;

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            topics.iter().map(|topic| topic.author_id),
            locale.as_str(),
            Some(default_locale),
        )
        .await?;
        let items = topics
            .into_iter()
            .map(|topic| {
                let author_profile = topic
                    .author_id
                    .and_then(|author_id| author_profiles.get(&author_id).cloned());
                map_topic_list_item(topic, author_profile)
            })
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.topics",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(ForumTopicPage { items, next_cursor })
    }

    async fn forum_category(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<GqlForumCategory>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_CATEGORIES_READ],
            "Permission denied: forum_categories:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let audience_context = category_read_audience_port_context(
            ForumCategoryReadTransport::Graphql,
            ForumCategoryReadOperation::SelectedCategory,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let service = forum_runtime(ctx).category_audience_read_service(db.clone());
        let category = match service
            .get_authenticated_owner_visible_with_audience_context(
                storage,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                audience_context,
                id,
                Some(default_locale),
            )
            .await
        {
            Ok(category) => category,
            Err(ForumError::CategoryNotFound(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };

        Ok(Some(map_category_response(category)))
    }

    async fn forum_topic(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<GqlForumTopic>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::SelectedTopic,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let service = super::forum_graphql_runtime(ctx)
            .topic_audience_read_service(db.clone(), event_bus.clone());
        let topic = match service
            .get_authenticated_owner_visible_with_audience_context(
                storage,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                audience_context,
                id,
                Some(default_locale),
            )
            .await
        {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            [topic.author_id],
            locale.as_str(),
            Some(default_locale),
        )
        .await?;
        let author_profile = topic
            .author_id
            .and_then(|author_id| author_profiles.get(&author_id).cloned());
        Ok(Some(map_topic_response(topic, author_profile)))
    }

    async fn forum_replies(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        locale: Option<String>,
        after: Option<String>,
        per_page: Option<i32>,
    ) -> Result<ForumReplyPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_REPLIES_LIST],
            "Permission denied: forum_replies:list required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => {
                forum_runtime(ctx)
                    .default_replies_per_page(tenant_id)
                    .await?
            }
        };
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let filter = crate::ListRepliesFilter {
            locale: Some(locale.clone()),
            after,
            per_page,
        };
        let audience_context = reply_read_audience_port_context(
            ForumReplyReadTransport::Graphql,
            ForumReplyReadOperation::ReplyList,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let service = forum_runtime(ctx).reply_audience_read_service(db.clone(), event_bus.clone());

        let started_at = Instant::now();
        let page = service
            .list_response_authenticated_owner_visible_with_audience_context(
                storage,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                audience_context,
                topic_id,
                filter,
                Some(default_locale),
                None,
            )
            .await?;
        metrics::record_read_path_query(
            "graphql",
            "forum.replies",
            "exact_reply_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );

        let next_cursor = page.next_cursor;
        let replies = page.items;

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            replies.iter().map(|reply| reply.author_id),
            locale.as_str(),
            Some(default_locale),
        )
        .await?;
        let items = replies
            .into_iter()
            .map(|reply| {
                let author_profile = reply
                    .author_id
                    .and_then(|author_id| author_profiles.get(&author_id).cloned());
                map_reply_response(reply, author_profile)
            })
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.replies",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(ForumReplyPage { items, next_cursor })
    }

    async fn forum_user_stats(
        &self,
        ctx: &Context<'_>,
        user_id: Uuid,
    ) -> Result<GqlForumUserStats> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        let stats = UserStatsService::new(db.clone())
            .get(
                tenant_id,
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions),
                user_id,
            )
            .await?;
        Ok(GqlForumUserStats {
            user_id: stats.user_id,
            topic_count: stats.topic_count,
            reply_count: stats.reply_count,
            solution_count: stats.solution_count,
            updated_at: stats.updated_at,
        })
    }

    async fn forum_widget_catalog(&self, ctx: &Context<'_>) -> Result<GqlForumWidgetCatalog> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        Ok(map_widget_catalog(ForumWidgetContractService::catalog()))
    }

    async fn forum_storefront_categories(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        #[graphql(default)] pagination: PaginationInput,
    ) -> Result<ForumCategoryConnection> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();

        let requested_limit = pagination.requested_limit();
        let (offset, limit) =
            super::error_extension::normalize_page_backed_pagination(&pagination)?;
        let page_number = (offset / limit + 1) as u64;
        let per_page = limit as u64;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(ForumCategoryConnection::new(Vec::new(), 0, offset, limit));
        };
        let default_locale = publication.default_locale();
        let locale = publication.requested().to_owned();
        let service = forum_runtime(ctx)
            .category_audience_read_service(db.clone())
            .with_publication_locales(publication.policy());

        let started_at = Instant::now();
        let page = if let Some(auth) = ctx.data_opt::<AuthContext>() {
            let audience_context = category_read_audience_port_context(
                ForumCategoryReadTransport::Graphql,
                ForumCategoryReadOperation::CategoryList,
                tenant_id,
                auth,
                ctx.data_opt::<RequestContext>(),
                locale.as_str(),
            )?;
            service
                .list_authenticated_storefront_visible_with_audience_context(
                    storage,
                    SecurityContext::from_permission_snapshot(
                        Some(auth.user_id),
                        &auth.permissions,
                    ),
                    audience_context,
                    page_number,
                    per_page,
                    Some(default_locale),
                )
                .await?
        } else {
            service
                .list_public_storefront_visible_with_locale_fallback(
                    storage,
                    &locale,
                    page_number,
                    per_page,
                    Some(default_locale),
                )
                .await?
        };
        metrics::record_read_path_query(
            "graphql",
            "forum.storefront_categories",
            "exact_category_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.total,
        );

        let provider = forum_runtime(ctx).public_image_provider();
        let channel = ctx
            .data_opt::<RequestContext>()
            .and_then(|request| request.channel_slug.as_deref());
        let mut images = crate::category_images::resolve_category_images(
            provider,
            tenant_id,
            &locale,
            channel,
            page.items
                .iter()
                .map(|item| (item.id, item.image_media_id, item.cover_media_id))
                .collect(),
        )
        .await;
        let items = page
            .items
            .into_iter()
            .map(|item| {
                let presentation = images.remove(&item.id).unwrap_or_default();
                let mut item = map_category_list_item(item);
                item.image_url = presentation.image_url;
                item.cover_url = presentation.cover_url;
                item
            })
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.storefront_categories",
            Some(requested_limit),
            per_page,
            items.len(),
        );

        Ok(ForumCategoryConnection::new(
            items,
            page.total as i64,
            offset,
            limit,
        ))
    }

    async fn forum_storefront_category_tree(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<GqlForumCategoryTree> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(GqlForumCategoryTree::from(crate::CategoryTreeResponse {
                roots: Vec::new(),
                total_nodes: 0,
                max_depth: 0,
            }));
        };
        let default_locale = publication.default_locale();
        let locale = publication.requested().to_owned();
        let service = forum_runtime(ctx)
            .category_audience_read_service(db.clone())
            .with_publication_locales(publication.policy());

        let started_at = Instant::now();
        let tree = if let Some(auth) = ctx.data_opt::<AuthContext>() {
            let audience_context = category_read_audience_port_context(
                ForumCategoryReadTransport::Graphql,
                ForumCategoryReadOperation::CategoryTree,
                tenant_id,
                auth,
                ctx.data_opt::<RequestContext>(),
                locale.as_str(),
            )?;
            service
                .tree_authenticated_owner_visible_with_audience_context(
                    storage,
                    SecurityContext::from_permission_snapshot(
                        Some(auth.user_id),
                        &auth.permissions,
                    ),
                    audience_context,
                    CategoryTreeQuery {
                        locale: Some(locale.clone()),
                        fallback_locale: Some(default_locale.to_owned()),
                    },
                )
                .await?
        } else {
            service
                .tree_public_storefront_visible_with_locale_fallback(
                    storage,
                    locale.as_str(),
                    Some(default_locale),
                )
                .await?
        };

        metrics::record_read_path_query(
            "graphql",
            "forum.storefront_category_tree",
            "exact_category_audience_owner",
            started_at.elapsed().as_secs_f64(),
            tree.total_nodes as u64,
        );
        metrics::record_read_path_budget(
            "graphql",
            "forum.storefront_category_tree",
            None,
            MAX_FORUM_CATEGORY_TREE_NODES,
            tree.total_nodes as usize,
        );

        let channel = ctx
            .data_opt::<RequestContext>()
            .and_then(|request| request.channel_slug.as_deref());
        let images = crate::category_images::resolve_tree_images(
            forum_runtime(ctx).public_image_provider(),
            tenant_id,
            &locale,
            channel,
            &tree.roots,
        )
        .await;
        Ok(GqlForumCategoryTree::from(tree).with_images(images))
    }

    async fn forum_storefront_replies(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,

        locale: Option<String>,
        after: Option<String>,
        per_page: Option<i32>,
    ) -> Result<ForumReplyPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => {
                forum_runtime(ctx)
                    .default_replies_per_page(tenant_id)
                    .await?
            }
        };
        crate::topic_read_transport::validate_forum_read_context(
            storage.for_adapter(),
            ctx.data_opt::<AuthContext>(),
            ctx.data_opt::<RequestContext>(),
        )?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(ForumReplyPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let locale = publication.requested().to_owned();
        let default_locale = publication.default_locale();
        let filter = crate::ListRepliesFilter {
            locale: Some(locale.clone()),
            after,
            per_page,
        };
        let service = forum_runtime(ctx)
            .reply_audience_read_service(db.clone(), event_bus.clone())
            .with_publication_locales(publication.policy());

        let started_at = Instant::now();
        let page = if let Some(auth) = ctx.data_opt::<AuthContext>() {
            let audience_context = reply_read_audience_port_context(
                ForumReplyReadTransport::Graphql,
                ForumReplyReadOperation::ReplyList,
                tenant_id,
                auth,
                ctx.data_opt::<RequestContext>(),
                locale.as_str(),
            )?;
            service
                .list_authenticated_storefront_visible_with_audience_context(
                    storage,
                    SecurityContext::from_permission_snapshot(
                        Some(auth.user_id),
                        &auth.permissions,
                    ),
                    audience_context,
                    topic_id,
                    filter,
                    Some(default_locale),
                    Some(&PUBLIC_REPLY_STATUSES),
                )
                .await?
        } else {
            service
                .list_public_storefront_visible_with_locale_fallback(
                    storage,
                    topic_id,
                    filter,
                    Some(default_locale),
                    public_channel_slug(ctx).as_deref(),
                    Some(&PUBLIC_REPLY_STATUSES),
                )
                .await?
        };
        metrics::record_read_path_query(
            "graphql",
            "forum.storefront_replies",
            "exact_reply_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );

        let next_cursor = page.next_cursor;
        let replies = page.items;

        let author_profiles = load_author_profiles_map(
            ctx,
            tenant_id,
            replies.iter().map(|reply| reply.author_id),
            locale.as_str(),
            Some(default_locale),
        )
        .await?;
        let items = replies
            .into_iter()
            .map(|reply| {
                let author_profile = reply
                    .author_id
                    .and_then(|author_id| author_profiles.get(&author_id).cloned());
                map_reply_response(reply, author_profile)
            })
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.storefront_replies",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(ForumReplyPage { items, next_cursor })
    }
}

fn forum_runtime(ctx: &Context<'_>) -> ForumGraphqlRuntimeData {
    ctx.data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default()
}

fn map_category_list_item(category: CategoryListItem) -> GqlForumCategory {
    GqlForumCategory {
        id: category.id,
        requested_locale: category.requested_locale,
        locale: category.locale,
        effective_locale: category.effective_locale,
        available_locales: category.available_locales,
        name: category.name,
        slug: category.slug,
        description: category.description,
        icon: category.icon,
        color: category.color,
        image_url: None,
        cover_url: None,
        parent_id: category.parent_id,
        position: 0,
        topic_count: category.topic_count,
        reply_count: category.reply_count,
        moderated: false,
        is_subscribed: category.is_subscribed,
    }
}

fn map_category_response(category: CategoryResponse) -> GqlForumCategory {
    GqlForumCategory {
        id: category.id,
        requested_locale: category.requested_locale,
        locale: category.locale,
        effective_locale: category.effective_locale,
        available_locales: category.available_locales,
        name: category.name,
        slug: category.slug,
        description: category.description,
        icon: category.icon,
        color: category.color,
        image_url: None,
        cover_url: None,
        parent_id: category.parent_id,
        position: category.position,
        topic_count: category.topic_count,
        reply_count: category.reply_count,
        moderated: category.moderated,
        is_subscribed: category.is_subscribed,
    }
}

fn map_topic_list_item(
    topic: TopicListItem,
    author_profile: Option<GqlProfileSummary>,
) -> GqlForumTopicListItem {
    GqlForumTopicListItem {
        id: topic.id,
        cover_url: None,
        requested_locale: topic.requested_locale,
        locale: topic.locale,
        effective_locale: topic.effective_locale,
        available_locales: topic.available_locales,
        category_id: topic.category_id,
        author_id: topic.author_id,
        author_profile,
        title: topic.title,
        slug: topic.slug,
        metadata: topic.metadata,
        status: topic.status,
        is_deleted: topic.is_deleted,
        tag_terms: topic.tag_terms.into_iter().map(Into::into).collect(),
        channel_slugs: topic.channel_slugs,
        vote_score: topic.vote_score,
        current_user_vote: topic.current_user_vote,
        is_subscribed: topic.is_subscribed,
        solution_reply_id: topic.solution_reply_id,
        is_pinned: topic.is_pinned,
        is_locked: topic.is_locked,
        reply_count: topic.reply_count,
        created_at: topic.created_at,
    }
}

fn map_topic_response(
    topic: TopicResponse,
    author_profile: Option<GqlProfileSummary>,
) -> GqlForumTopic {
    GqlForumTopic {
        id: topic.id,
        cover_url: None,
        quote_revision_id: topic.quote_revision_id,
        saved_quotes: topic.saved_quotes.into_iter().map(Into::into).collect(),
        requested_locale: topic.requested_locale,
        locale: topic.locale,
        effective_locale: topic.effective_locale,
        available_locales: topic.available_locales,
        category_id: topic.category_id,
        author_id: topic.author_id,
        author_profile,
        title: topic.title,
        slug: topic.slug,
        body: topic.body,
        body_plain_text: topic.body_plain_text,
        metadata: topic.metadata,
        status: topic.status,
        is_deleted: topic.is_deleted,
        tags: topic.tags,
        tag_terms: topic.tag_terms.into_iter().map(Into::into).collect(),
        channel_slugs: topic.channel_slugs,
        vote_score: topic.vote_score,
        current_user_vote: topic.current_user_vote,
        is_subscribed: topic.is_subscribed,
        solution_reply_id: topic.solution_reply_id,
        can_manage_solution: false,
        can_manage_cover: false,
        is_pinned: topic.is_pinned,
        is_locked: topic.is_locked,
        reply_count: topic.reply_count,
        created_at: topic.created_at,
        updated_at: topic.updated_at,
    }
}

fn map_reply_response(
    reply: ReplyResponse,
    author_profile: Option<GqlProfileSummary>,
) -> GqlForumReply {
    GqlForumReply {
        id: reply.id,
        quote_revision_id: reply.quote_revision_id,
        saved_quotes: reply.saved_quotes.into_iter().map(Into::into).collect(),
        requested_locale: reply.requested_locale,
        locale: reply.locale,
        effective_locale: reply.effective_locale,
        available_locales: reply.available_locales,
        topic_id: reply.topic_id,
        author_id: reply.author_id,
        author_profile,
        content: reply.content,
        content_plain_text: reply.content_plain_text,
        is_deleted: reply.is_deleted,
        status: reply.status,
        vote_score: reply.vote_score,
        current_user_vote: reply.current_user_vote,
        is_solution: reply.is_solution,
        parent_reply_id: reply.parent_reply_id,
        created_at: reply.created_at,
        updated_at: reply.updated_at,
    }
}

fn map_widget_catalog(catalog: ForumWidgetCatalogResponse) -> GqlForumWidgetCatalog {
    GqlForumWidgetCatalog {
        catalog_version: catalog.catalog_version,
        builder_contract_version: catalog.builder_contract_version,
        consumer_min_version: catalog.consumer_min_version,
        compatibility_matrix: catalog
            .compatibility_matrix
            .into_iter()
            .map(|entry| GqlForumWidgetCompatibilityEntry {
                provider_contract_version: entry.provider_contract_version,
                consumer_min_version: entry.consumer_min_version,
            })
            .collect(),
        items: catalog
            .items
            .into_iter()
            .map(|item| GqlForumWidgetCatalogItem {
                widget_type: item.widget_type,
                data_contract_version: item.data_contract_version,
                props_schema: item.props_schema,
                capability_requirements: GqlForumWidgetCapabilityRequirements {
                    preview: item.capability_requirements.preview,
                    publish: item.capability_requirements.publish,
                    moderation_view: item.capability_requirements.moderation_view,
                },
                fallback_mode: item.fallback_mode,
                error_mapping: GqlForumWidgetErrorMapping {
                    validation: item.error_mapping.validation,
                    sanitize: item.error_mapping.sanitize,
                    rbac: item.error_mapping.rbac,
                    runtime: item.error_mapping.runtime,
                },
            })
            .collect(),
    }
}

fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request| request.channel_slug.clone())
}
