use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_api::graphql::{GraphQLError, require_module_enabled, resolve_graphql_locale};
use rustok_api::{AuthContext, Permission, RequestContext};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumError, ForumStorefrontUnreadTopic, ForumTopicReadOperation, ForumTopicReadState,
    ForumTopicReadTransport, ListTopicsFilter, MarkForumTopicsReadBatchInput,
    MarkForumTopicsReadBatchResult, topic_read_audience_port_context,
};

use super::{
    ForumGraphqlRuntimeData, GqlForumTopicsReadBatchResult, MarkForumTopicsReadBatchGraphqlInput,
};

const MODULE_SLUG: &str = "forum";
const MAX_STOREFRONT_UNREAD_LIMIT: u64 = 100;

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumStorefrontUnreadTopic {
    pub id: Uuid,
    pub cover_url: Option<String>,
    pub effective_locale: String,
    pub category_id: Uuid,
    pub author_id: Option<Uuid>,
    pub title: String,
    pub slug: String,
    pub tag_terms: Vec<super::GqlForumTopicTag>,
    pub status: String,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub reply_count: i32,
    pub solution_reply_id: Option<Uuid>,
    pub created_at: String,
    pub read_state_explicit: bool,
    pub last_read_position: i64,
    pub last_read_revision: i64,
    pub unread_count: i64,
    pub has_unread_topic_revision: bool,
    pub is_unread: bool,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumStorefrontUnreadTopicPage {
    pub items: Vec<GqlForumStorefrontUnreadTopic>,
    /// Opaque cursor for the next page; absent when this is the last page. Topics are not counted.
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumStorefrontTopicReadState {
    pub topic_id: Uuid,
    pub last_read_position: i64,
    pub last_read_revision: i64,
    pub explicit: bool,
    pub updated_at: Option<String>,
}

#[derive(Default)]
pub struct ForumStorefrontReadStateQuery;

#[Object]
impl ForumStorefrontReadStateQuery {
    async fn forum_storefront_unread_topics(
        &self,
        ctx: &Context<'_>,
        category_id: Option<Uuid>,
        locale: Option<String>,
        after: Option<String>,
        limit: Option<i32>,
        #[graphql(default)] unread_only: bool,
        search: Option<String>,
        order: Option<crate::ForumTopicListOrder>,
        #[graphql(default)] solved_only: bool,
        tag_id: Option<Uuid>,
    ) -> Result<GqlForumStorefrontUnreadTopicPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_LIST],
            "Permission denied: forum_topics:list required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(GqlForumStorefrontUnreadTopicPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let default_locale = publication.default_locale();
        let request = ctx.data::<RequestContext>()?;
        let runtime = ctx
            .data_opt::<ForumGraphqlRuntimeData>()
            .cloned()
            .unwrap_or_default();
        // An omitted `limit` follows the tenant's `topics_per_page` setting — the same rule the
        // public topic list applies — instead of a transport-local constant, so the widget and
        // this query cannot disagree about a configured page size.
        let limit = match limit {
            Some(value) => storefront_limit(value)?,
            None => {
                runtime
                    .default_topics_per_page(storage.for_adapter())
                    .await?
            }
        };
        let order = match order {
            Some(order) => order,
            None => runtime.default_topic_order(storage.for_adapter()).await?,
        };
        let locale = publication.requested().to_owned();
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::TopicList,
            storage.for_adapter(),
            auth,
            Some(request),
            locale.as_str(),
        )?;
        let page = runtime
            .storefront_read_state_service(db.clone(), event_bus.clone())
            .with_list_publication(publication.policy())
            .list_topics_with_unread_audience_visible(
                storage,
                forum_security(auth),
                audience_context,
                ListTopicsFilter {
                    search,
                    order,
                    solved_only,
                    tag_id,
                    category_id,
                    status: None,
                    locale: Some(locale.clone()),
                    after,
                    per_page: limit,
                },
                Some(default_locale),
                unread_only,
            )
            .await?;

        let mut covers = crate::topic_covers::resolve_topic_covers(
            db,
            runtime.public_image_provider(),
            storage.for_adapter(),
            &locale,
            request.channel_slug.as_deref(),
            page.items
                .iter()
                .map(|item| (item.topic.id, item.topic.effective_locale.clone()))
                .collect(),
        )
        .await;
        Ok(GqlForumStorefrontUnreadTopicPage {
            items: page
                .items
                .into_iter()
                .map(|item| {
                    let cover = covers.remove(&item.topic.id);
                    let mut topic = map_topic(item);
                    topic.cover_url = cover;
                    topic
                })
                .collect(),
            next_cursor: page.next_cursor,
        })
    }
}

#[derive(Default)]
pub struct ForumStorefrontReadStateMutation;

#[Object]
impl ForumStorefrontReadStateMutation {
    async fn mark_forum_storefront_topic_read(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        locale: Option<String>,
    ) -> Result<GqlForumStorefrontTopicReadState> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::MarkRead,
            storage.for_adapter(),
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let runtime = ctx
            .data_opt::<ForumGraphqlRuntimeData>()
            .cloned()
            .unwrap_or_default();

        let state = match runtime
            .storefront_read_state_service(db.clone(), event_bus.clone())
            .mark_topic_read_current_audience_visible(
                storage,
                topic_id,
                forum_security(auth),
                audience_context,
                Some(default_locale),
            )
            .await
        {
            Ok(state) => state,
            Err(ForumError::TopicNotFound(_)) => {
                return Err(<FieldError as GraphQLError>::not_found(
                    "Forum topic is unavailable",
                ));
            }
            Err(error) => return Err(error.into()),
        };
        Ok(map_read_state(state))
    }

    async fn mark_forum_storefront_category_read(
        &self,
        ctx: &Context<'_>,
        category_id: Uuid,
        input: Option<MarkForumTopicsReadBatchGraphqlInput>,
        locale: Option<String>,
    ) -> Result<GqlForumTopicsReadBatchResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::MarkCategoryRead,
            storage.for_adapter(),
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let runtime = ctx
            .data_opt::<ForumGraphqlRuntimeData>()
            .cloned()
            .unwrap_or_default();

        let result = match runtime
            .storefront_read_state_service(db.clone(), event_bus.clone())
            .mark_category_read_audience_visible(
                storage,
                category_id,
                forum_security(auth),
                audience_context,
                storefront_batch_input(input.unwrap_or_default())?,
            )
            .await
        {
            Ok(result) => result,
            Err(ForumError::CategoryNotFound(_)) => {
                return Err(<FieldError as GraphQLError>::not_found(
                    "Forum category is unavailable",
                ));
            }
            Err(error) => return Err(error.into()),
        };
        Ok(map_batch_result(result))
    }

    async fn mark_all_forum_storefront_topics_read(
        &self,
        ctx: &Context<'_>,
        input: Option<MarkForumTopicsReadBatchGraphqlInput>,
        locale: Option<String>,
    ) -> Result<GqlForumTopicsReadBatchResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_READ],
            "Permission denied: forum_topics:read required",
        )?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::MarkAllRead,
            storage.for_adapter(),
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let runtime = ctx
            .data_opt::<ForumGraphqlRuntimeData>()
            .cloned()
            .unwrap_or_default();

        let result = runtime
            .storefront_read_state_service(db.clone(), event_bus.clone())
            .mark_all_read_audience_visible(
                storage,
                forum_security(auth),
                audience_context,
                storefront_batch_input(input.unwrap_or_default())?,
            )
            .await?;
        Ok(map_batch_result(result))
    }
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions)
}

fn storefront_limit(limit: i32) -> Result<u64> {
    let limit = u64::try_from(limit).map_err(|_| {
        <FieldError as GraphQLError>::bad_user_input(
            "Forum storefront unread limit must be positive",
        )
    })?;
    if !(1..=MAX_STOREFRONT_UNREAD_LIMIT).contains(&limit) {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Forum storefront unread limit must be between 1 and 100",
        ));
    }
    Ok(limit)
}

fn storefront_batch_input(
    input: MarkForumTopicsReadBatchGraphqlInput,
) -> Result<MarkForumTopicsReadBatchInput> {
    let limit = input
        .limit
        .map(|value| {
            u64::try_from(value).map_err(|_| {
                <FieldError as GraphQLError>::bad_user_input(
                    "Forum storefront bulk read limit must be nonnegative",
                )
            })
        })
        .transpose()?;
    Ok(MarkForumTopicsReadBatchInput {
        cursor: input.cursor,
        limit,
    })
}

fn map_topic(item: ForumStorefrontUnreadTopic) -> GqlForumStorefrontUnreadTopic {
    GqlForumStorefrontUnreadTopic {
        id: item.topic.id,
        cover_url: None,
        effective_locale: item.topic.effective_locale,
        category_id: item.topic.category_id,
        author_id: item.topic.author_id,
        title: item.topic.title,
        slug: item.topic.slug,
        tag_terms: item.topic.tag_terms.into_iter().map(Into::into).collect(),
        status: item.topic.status,
        is_pinned: item.topic.is_pinned,
        is_locked: item.topic.is_locked,
        reply_count: item.topic.reply_count,
        solution_reply_id: item.topic.solution_reply_id,
        created_at: item.topic.created_at,
        read_state_explicit: item.read_state_explicit,
        last_read_position: item.last_read_position,
        last_read_revision: item.last_read_revision,
        unread_count: item.unread_count,
        has_unread_topic_revision: item.has_unread_topic_revision,
        is_unread: item.is_unread,
    }
}

fn map_read_state(state: ForumTopicReadState) -> GqlForumStorefrontTopicReadState {
    GqlForumStorefrontTopicReadState {
        topic_id: state.topic_id,
        last_read_position: state.last_read_position,
        last_read_revision: state.last_read_revision,
        explicit: state.explicit,
        updated_at: state.updated_at,
    }
}

fn map_batch_result(result: MarkForumTopicsReadBatchResult) -> GqlForumTopicsReadBatchResult {
    GqlForumTopicsReadBatchResult {
        processed: result.processed as i64,
        next_cursor: result.next_cursor,
        has_more: result.has_more,
        snapshot_at: result.snapshot_at,
    }
}
