use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::topic_reply_range_model::{
    ForumReplyRangeMoveCandidate, ForumReplyRangeMoveCommand, ForumReplyRangeMoveReceipt,
};

use super::topic_candidates::{
    ForumCursorItem, ForumCursorPageCollector, FORUM_ADMIN_CURSOR_PAGE_SIZE,
};

impl ForumCursorItem for ForumReplyRangeMoveCandidate {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

pub type ApiError = String;

const CANDIDATES_QUERY: &str = "query ForumAdminReplyRangeCandidates($locale: String, $after: String, $perPage: Int) { forumTopics(locale: $locale, after: $after, perPage: $perPage) { nextCursor items { id locale title category_id: categoryId reply_count: replyCount } } }";
const MOVE_REPLY_RANGE_MUTATION: &str = "mutation ForumAdminMoveReplyRange($sourceTopicId: UUID!, $input: MoveForumTopicReplyRangeGraphqlInput!) { moveForumTopicReplyRange(sourceTopicId: $sourceTopicId, input: $input) { operation_id: operationId event_id: eventId source_topic_id: sourceTopicId target_topic_id: targetTopicId source_category_id: sourceCategoryId target_category_id: targetCategoryId actor_id: actorId reason source_start_position: sourceStartPosition source_end_position: sourceEndPosition target_start_position: targetStartPosition target_end_position: targetEndPosition moved_reply_count: movedReplyCount moved_published_reply_count: movedPublishedReplyCount source_resulting_published_reply_count: sourceResultingPublishedReplyCount target_resulting_published_reply_count: targetResultingPublishedReplyCount moved_solution_reply_id: movedSolutionReplyId source_resulting_solution_reply_id: sourceResultingSolutionReplyId target_resulting_solution_reply_id: targetResultingSolutionReplyId moved_at: movedAt } }";

#[derive(Debug, Deserialize)]
struct CandidatesResponse {
    #[serde(rename = "forumTopics")]
    forum_topics: CandidateConnection,
}

#[derive(Debug, Deserialize)]
struct CandidateConnection {
    items: Vec<ForumReplyRangeMoveCandidate>,
    #[serde(rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MoveResponse {
    #[serde(rename = "moveForumTopicReplyRange")]
    move_forum_topic_reply_range: ForumReplyRangeMoveReceipt,
}

#[derive(Debug, Serialize)]
struct CandidatesVariables {
    locale: Option<String>,
    after: Option<String>,
    #[serde(rename = "perPage")]
    per_page: i64,
}

#[derive(Debug, Serialize)]
struct MoveVariables {
    #[serde(rename = "sourceTopicId")]
    source_topic_id: String,
    input: MoveInput,
}

#[derive(Debug, Serialize)]
struct MoveInput {
    #[serde(rename = "operationId")]
    operation_id: String,
    #[serde(rename = "targetTopicId")]
    target_topic_id: String,
    #[serde(rename = "startPosition")]
    start_position: i64,
    #[serde(rename = "endPosition")]
    end_position: i64,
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
) -> Result<Vec<ForumReplyRangeMoveCandidate>, ApiError> {
    let mut collector = ForumCursorPageCollector::new("topic");
    let mut after: Option<String> = None;
    loop {
        let response: CandidatesResponse = request(
            CANDIDATES_QUERY,
            CandidatesVariables {
                locale: Some(locale.clone()),
                after: after.take(),
                per_page: FORUM_ADMIN_CURSOR_PAGE_SIZE,
            },
            token.clone(),
            tenant_slug.clone(),
        )
        .await?;
        match collector.push_page(
            response.forum_topics.items,
            response.forum_topics.next_cursor,
        )? {
            Some(cursor) => after = Some(cursor),
            None => return Ok(collector.finish()),
        }
    }
}

pub async fn move_reply_range(
    token: Option<String>,
    tenant_slug: Option<String>,
    command: ForumReplyRangeMoveCommand,
) -> Result<ForumReplyRangeMoveReceipt, ApiError> {
    let response: MoveResponse = request(
        MOVE_REPLY_RANGE_MUTATION,
        MoveVariables {
            source_topic_id: command.source_topic_id,
            input: MoveInput {
                operation_id: command.operation_id,
                target_topic_id: command.target_topic_id,
                start_position: command.start_position,
                end_position: command.end_position,
                reason: command.reason,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.move_forum_topic_reply_range)
}
