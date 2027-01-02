use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use async_graphql::{Context, Object, Result};
use prometheus::{IntCounterVec, Opts};
use rustok_api::{AuthContext, RequestContext, graphql::require_module_enabled};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumTopicReadOperation, ForumTopicReadTransport, TopicListItem,
    topic_read_audience_port_context,
};

use super::{ForumTopicPage, types::*};

const MODULE_SLUG: &str = "forum";
const STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_EXACT: &str = "exact";
const STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_FALLBACK: &str = "fallback";
const STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_MISSING: &str = "missing";

static FORUM_GRAPHQL_STOREFRONT_TOPIC_LIST_LOCALE_RESOLUTION_TOTAL: OnceLock<IntCounterVec> =
    OnceLock::new();
static FORUM_GRAPHQL_STOREFRONT_TOPIC_LIST_LOCALE_RESOLUTION_REGISTERED: AtomicBool =
    AtomicBool::new(false);

#[derive(Default)]
pub struct ForumStorefrontAudienceTopicsQuery;

#[Object]
impl ForumStorefrontAudienceTopicsQuery {
    /// Viewer-scoped storefront pagination through the exact richer-audience owner.
    ///
    /// An authenticated caller uses its own audience facts; a guest uses public
    /// discovery (including the tenant's anonymous-reading setting). Unread
    /// state remains on `forumStorefrontUnreadTopics`.
    async fn forum_storefront_audience_topics(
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
        super::require_public_forum_channel_enabled(ctx).await?;

        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(ForumTopicPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let default_locale = publication.default_locale();
        let tenant_id = storage.for_adapter();
        let request = ctx.data_opt::<RequestContext>();
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => {
                super::forum_graphql_runtime(ctx)
                    .default_topics_per_page(tenant_id)
                    .await?
            }
        };
        let locale = publication.requested().to_owned();

        let list_started_at = Instant::now();
        let service = super::forum_graphql_runtime(ctx)
            .topic_audience_list_service(db.clone(), event_bus.clone())
            .with_list_publication(publication.policy());
        let order = match order {
            Some(order) => order,
            None => {
                super::forum_graphql_runtime(ctx)
                    .default_topic_order(tenant_id)
                    .await?
            }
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
        let page = if let Some(auth) = ctx.data_opt::<AuthContext>() {
            let audience_context = topic_read_audience_port_context(
                ForumTopicReadTransport::Graphql,
                ForumTopicReadOperation::TopicList,
                tenant_id,
                auth,
                request,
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
                    filter,
                    Some(default_locale),
                )
                .await?
        } else {
            service
                .list_public_storefront_visible_with_locale_fallback(
                    storage,
                    filter,
                    Some(default_locale),
                    request.and_then(|request| request.channel_slug.as_deref()),
                )
                .await?
        };
        metrics::record_read_path_query(
            "graphql",
            "forum.storefront_audience_topics",
            "exact_audience_owner",
            list_started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );
        observe_storefront_topic_list_locale_resolution(&page.items);

        let mut covers = crate::topic_covers::resolve_topic_covers(
            db,
            super::forum_graphql_runtime(ctx).public_image_provider(),
            tenant_id,
            &locale,
            request.and_then(|request| request.channel_slug.as_deref()),
            page.items
                .iter()
                .map(|topic| (topic.id, topic.effective_locale.clone()))
                .collect(),
        )
        .await;
        let items = page
            .items
            .into_iter()
            .map(|topic| {
                let cover = covers.remove(&topic.id);
                let mut item = map_topic_list_item(topic);
                item.cover_url = cover;
                item
            })
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.storefront_audience_topics",
            requested_limit,
            per_page,
            items.len(),
        );

        Ok(ForumTopicPage {
            items,
            next_cursor: page.next_cursor,
        })
    }
}

fn storefront_topic_list_locale_resolution_outcome(
    requested_locale: &str,
    effective_locale: &str,
    available_locale_count: usize,
) -> &'static str {
    if available_locale_count == 0 {
        STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_MISSING
    } else if requested_locale == effective_locale {
        STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_EXACT
    } else {
        STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_FALLBACK
    }
}

fn forum_graphql_storefront_topic_list_locale_resolution_counter() -> Option<&'static IntCounterVec>
{
    let counter = FORUM_GRAPHQL_STOREFRONT_TOPIC_LIST_LOCALE_RESOLUTION_TOTAL.get_or_init(|| {
        IntCounterVec::new(
            Opts::new(
                "rustok_forum_graphql_storefront_topic_list_locale_resolution_total",
                "Forum GraphQL storefront topic-list items by fixed locale resolution outcome",
            ),
            &["outcome"],
        )
        // INVARIANT: valid alphanumeric metric name and label names.
        .expect("Forum GraphQL storefront topic-list locale metric descriptor must be valid")
    });

    if FORUM_GRAPHQL_STOREFRONT_TOPIC_LIST_LOCALE_RESOLUTION_REGISTERED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
        && rustok_telemetry::register_runtime_collector(Box::new(counter.clone())).is_err()
    {
        FORUM_GRAPHQL_STOREFRONT_TOPIC_LIST_LOCALE_RESOLUTION_REGISTERED
            .store(false, Ordering::Release);
        return None;
    }

    Some(counter)
}

fn observe_storefront_topic_list_locale_resolution(items: &[TopicListItem]) {
    let Some(counter) = forum_graphql_storefront_topic_list_locale_resolution_counter() else {
        return;
    };

    for item in items {
        let outcome = storefront_topic_list_locale_resolution_outcome(
            &item.requested_locale,
            &item.effective_locale,
            item.available_locales.len(),
        );
        counter.with_label_values(&[outcome]).inc();
    }
}

fn map_topic_list_item(topic: TopicListItem) -> GqlForumTopicListItem {
    GqlForumTopicListItem {
        id: topic.id,
        cover_url: None,
        requested_locale: topic.requested_locale,
        locale: topic.locale,
        effective_locale: topic.effective_locale,
        available_locales: topic.available_locales,
        category_id: topic.category_id,
        author_id: topic.author_id,
        author_profile: None,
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

#[cfg(test)]
mod tests {
    use super::{
        STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_EXACT, STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_FALLBACK,
        STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_MISSING,
        storefront_topic_list_locale_resolution_outcome,
    };

    #[test]
    fn storefront_topic_list_locale_outcomes_are_fixed_and_hide_locale_values() {
        assert_eq!(
            storefront_topic_list_locale_resolution_outcome("ru", "ru", 1),
            STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_EXACT
        );
        assert_eq!(
            storefront_topic_list_locale_resolution_outcome("tenant-secret", "different-secret", 2,),
            STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_FALLBACK
        );
        assert_eq!(
            storefront_topic_list_locale_resolution_outcome("tenant-secret", "tenant-secret", 0,),
            STOREFRONT_TOPIC_LIST_LOCALE_OUTCOME_MISSING
        );
    }
}
