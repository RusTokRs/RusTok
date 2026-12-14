use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::topic_move_model::{
    ForumTopicMoveCandidate, ForumTopicMoveCategory, ForumTopicMoveCommand, ForumTopicMoveReceipt,
};

use super::topic_candidates::{
    ForumCursorItem, ForumCursorPageCollector, FORUM_ADMIN_CURSOR_LOAD_LIMIT,
    FORUM_ADMIN_CURSOR_PAGE_SIZE,
};

impl ForumCursorItem for ForumTopicMoveCandidate {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

impl ForumCursorItem for ForumTopicMoveCategory {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

pub type ApiError = String;

const MOVE_TOPIC_CANDIDATES_QUERY: &str = "query ForumAdminTopicMoveTopics($locale: String, $after: String, $perPage: Int) { forumTopics(locale: $locale, after: $after, perPage: $perPage) { nextCursor items { id title category_id: categoryId } } }";
const MOVE_CATEGORY_CANDIDATES_QUERY: &str = "query ForumAdminTopicMoveCategories($locale: String, $pagination: PaginationInput!) { forumCategories(locale: $locale, pagination: $pagination) { items { id name } pageInfo { totalCount hasNextPage endCursor } } }";
const MOVE_TOPIC_MUTATION: &str = "mutation ForumAdminMoveTopic($topicId: UUID!, $input: MoveForumTopicGraphqlInput!) { moveForumTopic(topicId: $topicId, input: $input) { operation_id: operationId event_id: eventId topic_id: topicId source_category_id: sourceCategoryId target_category_id: targetCategoryId actor_id: actorId reason published_reply_count: publishedReplyCount moved_at: movedAt } }";

#[derive(Debug, Deserialize)]
struct TopicCandidatesResponse {
    #[serde(rename = "forumTopics")]
    forum_topics: TopicCandidateConnection,
}

#[derive(Debug, Deserialize)]
struct TopicCandidateConnection {
    items: Vec<ForumTopicMoveCandidate>,
    #[serde(rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CategoryCandidatesResponse {
    #[serde(rename = "forumCategories")]
    forum_categories: CategoryConnection,
}

#[derive(Debug, Deserialize)]
struct CategoryConnection {
    items: Vec<ForumTopicMoveCategory>,
    #[serde(rename = "pageInfo")]
    page_info: CategoryPageInfo,
}

#[derive(Debug, Deserialize)]
struct CategoryPageInfo {
    #[serde(rename = "totalCount")]
    total_count: i64,
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
    #[serde(rename = "endCursor")]
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MoveResponse {
    #[serde(rename = "moveForumTopic")]
    move_forum_topic: ForumTopicMoveReceipt,
}

#[derive(Debug, Serialize)]
struct TopicCandidatesVariables {
    locale: Option<String>,
    after: Option<String>,
    #[serde(rename = "perPage")]
    per_page: i64,
}

#[derive(Debug, Serialize)]
struct CategoryCandidatesVariables {
    locale: Option<String>,
    pagination: CategoryPaginationInput,
}

#[derive(Debug, Serialize)]
struct CategoryPaginationInput {
    first: i64,
    after: Option<String>,
}

#[derive(Debug, Serialize)]
struct MoveVariables {
    #[serde(rename = "topicId")]
    topic_id: String,
    input: MoveInput,
}

#[derive(Debug, Serialize)]
struct MoveInput {
    #[serde(rename = "operationId")]
    operation_id: String,
    #[serde(rename = "targetCategoryId")]
    target_category_id: String,
    reason: String,
}

async fn request<V, T>(
    query: &str,
    variables: V,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        token,
        tenant_slug,
        None,
    )
    .await
    .map_err(|error| error.to_string())
}

pub async fn fetch_candidates(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<(Vec<ForumTopicMoveCandidate>, Vec<ForumTopicMoveCategory>), ApiError> {
    let mut topic_collector = ForumCursorPageCollector::new("topic");
    let mut topic_after: Option<String> = None;
    let topics = loop {
        let response: TopicCandidatesResponse = request(
            MOVE_TOPIC_CANDIDATES_QUERY,
            TopicCandidatesVariables {
                locale: Some(locale.clone()),
                after: topic_after.take(),
                per_page: FORUM_ADMIN_CURSOR_PAGE_SIZE,
            },
            token.clone(),
            tenant_slug.clone(),
        )
        .await?;
        match topic_collector.push_page(
            response.forum_topics.items,
            response.forum_topics.next_cursor,
        )? {
            Some(cursor) => topic_after = Some(cursor),
            None => break topic_collector.finish(),
        }
    };

    let mut category_collector = ForumCursorPageCollector::new("category");
    let mut category_after: Option<String> = None;
    let mut category_total: Option<i64> = None;
    loop {
        let response: CategoryCandidatesResponse = request(
            MOVE_CATEGORY_CANDIDATES_QUERY,
            CategoryCandidatesVariables {
                locale: Some(locale.clone()),
                pagination: CategoryPaginationInput {
                    first: FORUM_ADMIN_CURSOR_PAGE_SIZE,
                    after: category_after.take(),
                },
            },
            token.clone(),
            tenant_slug.clone(),
        )
        .await?;
        let page = response.forum_categories;
        let total = page.page_info.total_count;
        if total < 0 || total as usize > FORUM_ADMIN_CURSOR_LOAD_LIMIT {
            return Err("Forum category count exceeds the owner limit".to_string());
        }
        if let Some(previous) = category_total {
            if previous != total {
                return Err("Forum category total changed during pagination".to_string());
            }
        }
        category_total = Some(total);

        let expected_length = (total as usize)
            .saturating_sub(category_collector.len())
            .min(FORUM_ADMIN_CURSOR_PAGE_SIZE as usize);
        if page.items.len() != expected_length {
            return Err("Forum category page is incomplete".to_string());
        }
        let expected_has_next =
            category_collector.len() + page.items.len() < total as usize;
        if page.page_info.has_next_page != expected_has_next {
            return Err("Forum category page info is inconsistent".to_string());
        }
        let next_cursor = if page.page_info.has_next_page {
            Some(
                page.page_info
                    .end_cursor
                    .ok_or_else(|| "Forum category pagination cursor is missing".to_string())?,
            )
        } else {
            None
        };
        match category_collector.push_page(page.items, next_cursor)? {
            Some(cursor) => category_after = Some(cursor),
            None => {
                if category_collector.len() != total as usize {
                    return Err("Forum category page is incomplete".to_string());
                }
                return Ok((topics, category_collector.finish()));
            }
        }
    }
}

pub async fn move_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    command: ForumTopicMoveCommand,
) -> Result<ForumTopicMoveReceipt, ApiError> {
    let response: MoveResponse = request(
        MOVE_TOPIC_MUTATION,
        MoveVariables {
            topic_id: command.topic_id,
            input: MoveInput {
                operation_id: command.operation_id,
                target_category_id: command.target_category_id,
                reason: command.reason,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.move_forum_topic)
}
