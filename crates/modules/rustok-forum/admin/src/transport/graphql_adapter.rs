use rustok_api::RichTextDocument;
use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use rustok_ui_core::normalize_ui_text;
use serde::{Deserialize, Serialize};

use super::topic_candidates::{FORUM_ADMIN_CURSOR_PAGE_SIZE, ForumCursorPageCollector};
use crate::locale_switch::{
    category_detail_for_editor, topic_detail_for_editor, topic_tags_for_update,
};
use crate::model::{
    CategoryDetail, CategoryDraft, HistoricalQuote, ReplyDraft, ReplyListItem, SavedQuoteReference,
    TopicDetail, TopicDraft, TopicListItem,
};

pub type ApiError = String;

const CATEGORY_QUERY: &str = "query ForumAdminCategory($id: UUID!, $locale: String) { forumCategory(id: $id, locale: $locale) { id requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales name slug description icon color parent_id: parentId position topic_count: topicCount reply_count: replyCount moderated } }";
const CREATE_CATEGORY_MUTATION: &str = "mutation ForumAdminCreateCategory($input: CreateForumCategoryInput!) { createForumCategory(input: $input) { id requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales name slug description icon color parent_id: parentId position topic_count: topicCount reply_count: replyCount moderated } }";
const UPDATE_CATEGORY_MUTATION: &str = "mutation ForumAdminUpdateCategory($id: UUID!, $input: UpdateForumCategoryInput!) { updateForumCategory(id: $id, input: $input) { id requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales name slug description icon color parent_id: parentId position topic_count: topicCount reply_count: replyCount moderated } }";
const MOVE_CATEGORY_MUTATION: &str = "mutation ForumAdminMoveCategory($categoryId: UUID!, $input: MoveForumCategoryInput!) { moveForumCategory(categoryId: $categoryId, input: $input) { moved { id } } }";
#[expect(
    dead_code,
    reason = "reserved for future category topic policy mutation"
)]
const SET_CATEGORY_TOPIC_POLICY_MUTATION: &str = "mutation ForumAdminSetCategoryTopicPolicy($categoryId: UUID!, $input: UpdateForumCategoryTopicPolicyInput!) { setForumCategoryTopicPolicy(categoryId: $categoryId, input: $input) { category_id allows_topics } }";
const ARCHIVE_CATEGORY_SUBTREE_MUTATION: &str = "mutation ForumAdminArchiveCategorySubtree($categoryId: UUID!) { archiveForumCategorySubtree(categoryId: $categoryId) { root_id archived } }";
const RESTORE_CATEGORY_SUBTREE_MUTATION: &str = "mutation ForumAdminRestoreCategorySubtree($categoryId: UUID!) { restoreForumCategorySubtree(categoryId: $categoryId) { root_id archived } }";
const DELETE_CATEGORY_MUTATION: &str =
    "mutation ForumAdminDeleteCategory($id: UUID!) { deleteForumCategory(id: $id) }";
const TOPICS_QUERY: &str = "query ForumAdminTopics($categoryId: UUID, $locale: String, $after: String, $perPage: Int) { forumTopics(categoryId: $categoryId, locale: $locale, after: $after, perPage: $perPage) { nextCursor items { id locale effective_locale: effectiveLocale category_id: categoryId author_id: authorId title slug status is_deleted: isDeleted is_pinned: isPinned is_locked: isLocked reply_count: replyCount created_at: createdAt } } }";
const TOPIC_QUERY: &str = "query ForumAdminTopic($id: UUID!, $locale: String) { forumTopic(id: $id, locale: $locale) { id quote_revision_id: quoteRevisionId saved_quotes: savedQuotes { target_kind: targetKind target_id: targetId revision_id: revisionId locale } requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales category_id: categoryId author_id: authorId title slug body { document html } body_plain_text: bodyPlainText status is_deleted: isDeleted tags is_pinned: isPinned is_locked: isLocked reply_count: replyCount created_at: createdAt updated_at: updatedAt } }";
const CREATE_TOPIC_MUTATION: &str = "mutation ForumAdminCreateTopic($input: CreateForumTopicInput!) { createForumTopic(input: $input) { id quote_revision_id: quoteRevisionId saved_quotes: savedQuotes { target_kind: targetKind target_id: targetId revision_id: revisionId locale } requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales category_id: categoryId author_id: authorId title slug body { document html } body_plain_text: bodyPlainText status is_deleted: isDeleted tags is_pinned: isPinned is_locked: isLocked reply_count: replyCount created_at: createdAt updated_at: updatedAt } }";
const UPDATE_TOPIC_MUTATION: &str = "mutation ForumAdminUpdateTopic($id: UUID!, $input: UpdateForumTopicInput!) { updateForumTopic(id: $id, input: $input) { id quote_revision_id: quoteRevisionId saved_quotes: savedQuotes { target_kind: targetKind target_id: targetId revision_id: revisionId locale } requested_locale: requestedLocale locale effective_locale: effectiveLocale available_locales: availableLocales category_id: categoryId author_id: authorId title slug body { document html } body_plain_text: bodyPlainText status is_deleted: isDeleted tags is_pinned: isPinned is_locked: isLocked reply_count: replyCount created_at: createdAt updated_at: updatedAt } }";
const DELETE_TOPIC_MUTATION: &str =
    "mutation ForumAdminDeleteTopic($id: UUID!) { deleteForumTopic(id: $id) }";
const RESTORE_TOPIC_MUTATION: &str =
    "mutation ForumAdminRestoreTopic($id: UUID!) { restoreForumTopic(id: $id) }";
const RESTORE_REPLY_MUTATION: &str =
    "mutation ForumAdminRestoreReply($id: UUID!) { restoreForumReply(id: $id) }";
const PIN_TOPIC_MUTATION: &str = "mutation ForumAdminPinTopic($id: UUID!, $pinned: Boolean!) { pinForumTopic(id: $id, pinned: $pinned) }";
const LOCK_TOPIC_MUTATION: &str = "mutation ForumAdminLockTopic($id: UUID!, $locked: Boolean!) { lockForumTopic(id: $id, locked: $locked) }";
const CLOSE_TOPIC_MUTATION: &str =
    "mutation ForumAdminCloseTopic($id: UUID!) { closeForumTopic(id: $id) }";
const REOPEN_TOPIC_MUTATION: &str =
    "mutation ForumAdminReopenTopic($id: UUID!) { reopenForumTopic(id: $id) }";
const DELETE_REPLY_MUTATION: &str =
    "mutation ForumAdminDeleteReply($id: UUID!) { deleteForumReply(id: $id) }";
const APPROVE_REPLY_MUTATION: &str = "mutation ForumAdminApproveReply($replyId: UUID!, $topicId: UUID!) { approveForumReply(replyId: $replyId, topicId: $topicId) }";
const REJECT_REPLY_MUTATION: &str = "mutation ForumAdminRejectReply($replyId: UUID!, $topicId: UUID!) { rejectForumReply(replyId: $replyId, topicId: $topicId) }";
const REPLIES_QUERY: &str = "query ForumAdminReplies($topicId: UUID!, $locale: String, $after: String, $perPage: Int) { forumReplies(topicId: $topicId, locale: $locale, after: $after, perPage: $perPage) { nextCursor items { id locale effective_locale: effectiveLocale topic_id: topicId author_id: authorId content_preview: contentPlainText status is_deleted: isDeleted parent_reply_id: parentReplyId created_at: createdAt } } }";
const CREATE_REPLY_MUTATION: &str = "mutation ForumAdminCreateReply($topicId: UUID!, $input: CreateForumReplyInput!) { createForumReply(topicId: $topicId, input: $input) { id locale effective_locale: effectiveLocale topic_id: topicId author_id: authorId content_preview: contentPlainText status is_deleted: isDeleted parent_reply_id: parentReplyId created_at: createdAt } }";

#[derive(Debug, Deserialize)]
struct CategoryResponse {
    #[serde(rename = "forumCategory")]
    forum_category: Option<CategoryDetail>,
}

#[derive(Debug, Deserialize)]
struct CreateCategoryResponse {
    #[serde(rename = "createForumCategory")]
    create_forum_category: CategoryDetail,
}

#[derive(Debug, Deserialize)]
struct UpdateCategoryResponse {
    #[serde(rename = "updateForumCategory")]
    update_forum_category: CategoryDetail,
}

#[derive(Debug, Deserialize)]
struct DeleteCategoryResponse {
    #[serde(rename = "deleteForumCategory")]
    delete_forum_category: bool,
}

#[derive(Debug, Deserialize)]
struct TopicsResponse {
    #[serde(rename = "forumTopics")]
    forum_topics: TopicConnection,
}

#[derive(Debug, Deserialize)]
struct TopicResponse {
    #[serde(rename = "forumTopic")]
    forum_topic: Option<TopicDetail>,
}

#[derive(Debug, Deserialize)]
struct CreateTopicResponse {
    #[serde(rename = "createForumTopic")]
    create_forum_topic: TopicDetail,
}

#[derive(Debug, Deserialize)]
struct UpdateTopicResponse {
    #[serde(rename = "updateForumTopic")]
    update_forum_topic: TopicDetail,
}

#[derive(Debug, Deserialize)]
struct DeleteTopicResponse {
    #[serde(rename = "deleteForumTopic")]
    delete_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct RestoreTopicResponse {
    #[serde(rename = "restoreForumTopic")]
    restore_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct RestoreReplyResponse {
    #[serde(rename = "restoreForumReply")]
    restore_forum_reply: bool,
}

#[derive(Debug, Deserialize)]
struct PinTopicResponse {
    #[serde(rename = "pinForumTopic")]
    pin_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct LockTopicResponse {
    #[serde(rename = "lockForumTopic")]
    lock_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct CloseTopicResponse {
    #[serde(rename = "closeForumTopic")]
    close_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct ReopenTopicResponse {
    #[serde(rename = "reopenForumTopic")]
    reopen_forum_topic: bool,
}

#[derive(Debug, Deserialize)]
struct DeleteReplyResponse {
    #[serde(rename = "deleteForumReply")]
    delete_forum_reply: bool,
}

#[derive(Debug, Deserialize)]
struct ApproveReplyResponse {
    #[serde(rename = "approveForumReply")]
    approve_forum_reply: bool,
}

#[derive(Debug, Deserialize)]
struct RejectReplyResponse {
    #[serde(rename = "rejectForumReply")]
    reject_forum_reply: bool,
}

#[derive(Debug, Deserialize)]
struct RepliesResponse {
    #[serde(rename = "forumReplies")]
    forum_replies: ReplyConnection,
}

#[derive(Debug, Deserialize)]
struct CreateReplyResponse {
    #[serde(rename = "createForumReply")]
    create_forum_reply: ReplyListItem,
}

#[derive(Debug, Deserialize)]
struct TopicConnection {
    items: Vec<TopicListItem>,
    #[serde(rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReplyConnection {
    items: Vec<ReplyListItem>,
    #[serde(rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
struct CategoryVariables {
    id: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct TopicsVariables {
    #[serde(rename = "categoryId")]
    category_id: Option<String>,
    locale: Option<String>,
    after: Option<String>,
    #[serde(rename = "perPage")]
    per_page: i32,
}

#[derive(Debug, Serialize)]
struct TopicVariables {
    id: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct RepliesVariables {
    #[serde(rename = "topicId")]
    topic_id: String,
    locale: Option<String>,
    after: Option<String>,
    #[serde(rename = "perPage")]
    per_page: i32,
}

#[derive(Debug, Serialize)]
struct CreateReplyVariables {
    #[serde(rename = "topicId")]
    topic_id: String,
    input: CreateReplyInput,
}

#[derive(Debug, Serialize)]
struct CategoryMutationVariables<T> {
    input: T,
}

#[derive(Debug, Serialize)]
struct CategoryUpdateVariables<T> {
    id: String,
    input: T,
}

#[derive(Debug, Serialize)]
struct CategoryMoveVariables {
    #[serde(rename = "categoryId")]
    category_id: String,
    input: MoveCategoryInput,
}

#[derive(Debug, Serialize)]
struct TopicMutationVariables<T> {
    input: T,
}

#[derive(Debug, Serialize)]
struct TopicUpdateVariables<T> {
    id: String,
    input: T,
}

#[derive(Debug, Serialize)]
struct IdVariables {
    id: String,
}

#[derive(Debug, Serialize)]
struct PinTopicVariables {
    id: String,
    pinned: bool,
}

#[derive(Debug, Serialize)]
struct LockTopicVariables {
    id: String,
    locked: bool,
}

#[derive(Debug, Serialize)]
struct ModerateReplyVariables {
    #[serde(rename = "replyId")]
    reply_id: String,
    #[serde(rename = "topicId")]
    topic_id: String,
}

#[derive(Debug, Serialize)]
struct CreateCategoryInput {
    locale: String,
    name: String,
    slug: String,
    description: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    #[serde(rename = "parentId")]
    parent_id: Option<String>,
    position: Option<i32>,
    moderated: bool,
}

#[derive(Debug, Serialize)]
struct UpdateCategoryInput {
    locale: String,
    name: Option<String>,
    slug: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    moderated: Option<bool>,
}

#[derive(Debug, Serialize)]
struct MoveCategoryInput {
    #[serde(rename = "parentId")]
    parent_id: Option<String>,
    position: i32,
}

#[derive(Debug, Serialize)]
#[expect(
    dead_code,
    reason = "reserved for future category topic policy mutation variables"
)]
struct CategoryTopicPolicyVariables {
    #[serde(rename = "categoryId")]
    category_id: String,
    input: UpdateCategoryTopicPolicyInput,
}

#[derive(Debug, Serialize)]
#[expect(dead_code, reason = "reserved for future category topic policy input")]
struct UpdateCategoryTopicPolicyInput {
    #[serde(rename = "allows_topics")]
    allows_topics: bool,
}

#[derive(Debug, Serialize)]
struct CategorySubtreeVariables {
    #[serde(rename = "categoryId")]
    category_id: String,
}

#[derive(Debug, Serialize)]
struct CreateTopicInput {
    locale: String,
    #[serde(rename = "categoryId")]
    category_id: String,
    title: String,
    slug: Option<String>,
    body: RichTextDocument,
    metadata: Option<serde_json::Value>,
    tags: Vec<String>,
    #[serde(rename = "channelSlugs")]
    channel_slugs: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct UpdateTopicInput {
    locale: String,
    #[serde(rename = "expectedSourceRevisionId")]
    expected_source_revision_id: Option<String>,
    #[serde(
        rename = "removeQuoteRevisionIds",
        skip_serializing_if = "Vec::is_empty"
    )]
    remove_quote_revision_ids: Vec<String>,
    title: Option<String>,
    body: Option<RichTextDocument>,
    metadata: Option<serde_json::Value>,
    tags: Option<Vec<String>>,
    #[serde(rename = "channelSlugs")]
    channel_slugs: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct CreateReplyInput {
    locale: String,
    content: RichTextDocument,
    #[serde(rename = "parentReplyId")]
    parent_reply_id: Option<String>,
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
    .map_err(|err| err.to_string())
}

pub async fn fetch_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<CategoryDetail, ApiError> {
    let response: CategoryResponse = request(
        CATEGORY_QUERY,
        CategoryVariables {
            id: id.clone(),
            locale: Some(locale),
        },
        token,
        tenant_slug,
    )
    .await?;
    response
        .forum_category
        .map(category_detail_for_editor)
        .ok_or_else(|| format!("Forum category not found: {id}"))
}

pub async fn create_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    draft: CategoryDraft,
) -> Result<CategoryDetail, ApiError> {
    let response: CreateCategoryResponse = request(
        CREATE_CATEGORY_MUTATION,
        CategoryMutationVariables {
            input: create_category_input(draft),
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.create_forum_category)
}

pub async fn update_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    draft: CategoryDraft,
) -> Result<CategoryDetail, ApiError> {
    let response: UpdateCategoryResponse = request(
        UPDATE_CATEGORY_MUTATION,
        CategoryUpdateVariables {
            id,
            input: update_category_input(draft),
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.update_forum_category)
}

pub async fn move_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    category_id: String,
    parent_id: Option<String>,
    position: u32,
) -> Result<(), ApiError> {
    let position = i32::try_from(position)
        .map_err(|_| "Category position exceeds GraphQL integer range".to_string())?;
    let _: serde_json::Value = request(
        MOVE_CATEGORY_MUTATION,
        CategoryMoveVariables {
            category_id,
            input: MoveCategoryInput {
                parent_id,
                position,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(())
}

pub async fn delete_category(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: DeleteCategoryResponse = request(
        DELETE_CATEGORY_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.delete_forum_category {
        Ok(())
    } else {
        Err("Forum category delete returned false".to_string())
    }
}

#[expect(
    dead_code,
    reason = "reserved for future category topic policy mutation helper"
)]
pub async fn set_category_topic_policy(
    token: Option<String>,
    tenant_slug: Option<String>,
    category_id: String,
    allows_topics: bool,
) -> Result<(), ApiError> {
    let _: serde_json::Value = request(
        SET_CATEGORY_TOPIC_POLICY_MUTATION,
        CategoryTopicPolicyVariables {
            category_id,
            input: UpdateCategoryTopicPolicyInput { allows_topics },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(())
}

pub async fn archive_category_subtree(
    token: Option<String>,
    tenant_slug: Option<String>,
    category_id: String,
) -> Result<(), ApiError> {
    let _: serde_json::Value = request(
        ARCHIVE_CATEGORY_SUBTREE_MUTATION,
        CategorySubtreeVariables { category_id },
        token,
        tenant_slug,
    )
    .await?;
    Ok(())
}

pub async fn restore_category_subtree(
    token: Option<String>,
    tenant_slug: Option<String>,
    category_id: String,
) -> Result<(), ApiError> {
    let _: serde_json::Value = request(
        RESTORE_CATEGORY_SUBTREE_MUTATION,
        CategorySubtreeVariables { category_id },
        token,
        tenant_slug,
    )
    .await?;
    Ok(())
}

pub async fn fetch_topics(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
    category_id: Option<String>,
) -> Result<Vec<TopicListItem>, ApiError> {
    let mut collector = ForumCursorPageCollector::new("topic");
    let mut after: Option<String> = None;
    loop {
        let response: TopicsResponse = request(
            TOPICS_QUERY,
            TopicsVariables {
                category_id: category_id.clone().filter(|value| !value.trim().is_empty()),
                locale: Some(locale.clone()),
                after: after.take(),
                per_page: FORUM_ADMIN_CURSOR_PAGE_SIZE as i32,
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

const HISTORICAL_QUOTE_QUERY: &str = "query ForumAdminHistoricalQuote($targetKind: GqlForumQuoteTargetKind!, $targetId: UUID!, $revisionId: String!, $locale: String!) { forumQuoteContentOwner(targetKind: $targetKind, targetId: $targetId, revisionId: $revisionId, locale: $locale) { target_kind: targetKind target_id: targetId revision_id: revisionId locale title content_plain_text: contentPlainText } }";

#[derive(Deserialize)]
struct HistoricalQuoteResponse {
    #[serde(rename = "forumQuoteContentOwner")]
    quote: Option<HistoricalQuote>,
}

pub async fn fetch_historical_quote(
    token: Option<String>,
    tenant_slug: Option<String>,
    reference: SavedQuoteReference,
) -> Result<Option<HistoricalQuote>, ApiError> {
    let Some(target_kind) = crate::core::historical_quote_target_kind(&reference) else {
        return Ok(None);
    };
    let response: HistoricalQuoteResponse = request(
        HISTORICAL_QUOTE_QUERY,
        serde_json::json!({
            "targetKind": target_kind,
            "targetId": reference.target_id,
            "revisionId": reference.revision_id,
            "locale": reference.locale,
        }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response
        .quote
        .filter(|quote| crate::core::historical_quote_matches(&reference, quote)))
}

pub async fn fetch_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<TopicDetail, ApiError> {
    let response: TopicResponse = request(
        TOPIC_QUERY,
        TopicVariables {
            id: id.clone(),
            locale: Some(locale),
        },
        token,
        tenant_slug,
    )
    .await?;
    response
        .forum_topic
        .map(topic_detail_for_editor)
        .ok_or_else(|| format!("Forum topic not found: {id}"))
}

pub async fn create_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    draft: TopicDraft,
) -> Result<TopicDetail, ApiError> {
    let response: CreateTopicResponse = request(
        CREATE_TOPIC_MUTATION,
        TopicMutationVariables {
            input: create_topic_input(draft),
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.create_forum_topic)
}

pub async fn update_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    draft: TopicDraft,
) -> Result<TopicDetail, ApiError> {
    if draft.expected_source_revision_id.is_none() {
        return Err(
            "Forum editor source revision is unavailable; reopen the topic before saving".into(),
        );
    }
    let current = fetch_topic(
        token.clone(),
        tenant_slug.clone(),
        id.clone(),
        draft.locale.clone(),
    )
    .await?;
    let tags = topic_tags_for_update(&current, draft.tags.clone());
    let response: UpdateTopicResponse = request(
        UPDATE_TOPIC_MUTATION,
        TopicUpdateVariables {
            id,
            input: update_topic_input(draft, tags),
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.update_forum_topic)
}

pub async fn delete_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: DeleteTopicResponse = request(
        DELETE_TOPIC_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.delete_forum_topic {
        Ok(())
    } else {
        Err("Forum topic delete returned false".to_string())
    }
}

pub async fn restore_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: RestoreTopicResponse = request(
        RESTORE_TOPIC_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.restore_forum_topic {
        Ok(())
    } else {
        Err("Forum topic restore returned false".to_string())
    }
}

pub async fn restore_reply(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: RestoreReplyResponse = request(
        RESTORE_REPLY_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.restore_forum_reply {
        Ok(())
    } else {
        Err("Forum reply restore returned false".to_string())
    }
}

pub async fn pin_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    pinned: bool,
) -> Result<(), ApiError> {
    let response: PinTopicResponse = request(
        PIN_TOPIC_MUTATION,
        PinTopicVariables { id, pinned },
        token,
        tenant_slug,
    )
    .await?;
    if response.pin_forum_topic {
        Ok(())
    } else {
        Err("Forum topic pin returned false".to_string())
    }
}

pub async fn lock_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locked: bool,
) -> Result<(), ApiError> {
    let response: LockTopicResponse = request(
        LOCK_TOPIC_MUTATION,
        LockTopicVariables { id, locked },
        token,
        tenant_slug,
    )
    .await?;
    if response.lock_forum_topic {
        Ok(())
    } else {
        Err("Forum topic lock returned false".to_string())
    }
}

pub async fn close_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: CloseTopicResponse =
        request(CLOSE_TOPIC_MUTATION, IdVariables { id }, token, tenant_slug).await?;
    if response.close_forum_topic {
        Ok(())
    } else {
        Err("Forum topic close returned false".to_string())
    }
}

pub async fn reopen_topic(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: ReopenTopicResponse = request(
        REOPEN_TOPIC_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.reopen_forum_topic {
        Ok(())
    } else {
        Err("Forum topic reopen returned false".to_string())
    }
}

pub async fn delete_reply(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<(), ApiError> {
    let response: DeleteReplyResponse = request(
        DELETE_REPLY_MUTATION,
        IdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    if response.delete_forum_reply {
        Ok(())
    } else {
        Err("Forum reply delete returned false".to_string())
    }
}

pub async fn approve_reply(
    token: Option<String>,
    tenant_slug: Option<String>,
    reply_id: String,
    topic_id: String,
) -> Result<(), ApiError> {
    let response: ApproveReplyResponse = request(
        APPROVE_REPLY_MUTATION,
        ModerateReplyVariables { reply_id, topic_id },
        token,
        tenant_slug,
    )
    .await?;
    if response.approve_forum_reply {
        Ok(())
    } else {
        Err("Forum reply approve returned false".to_string())
    }
}

pub async fn reject_reply(
    token: Option<String>,
    tenant_slug: Option<String>,
    reply_id: String,
    topic_id: String,
) -> Result<(), ApiError> {
    let response: RejectReplyResponse = request(
        REJECT_REPLY_MUTATION,
        ModerateReplyVariables { reply_id, topic_id },
        token,
        tenant_slug,
    )
    .await?;
    if response.reject_forum_reply {
        Ok(())
    } else {
        Err("Forum reply reject returned false".to_string())
    }
}

pub async fn fetch_replies(
    token: Option<String>,
    tenant_slug: Option<String>,
    topic_id: String,
    locale: String,
) -> Result<Vec<ReplyListItem>, ApiError> {
    let mut collector = ForumCursorPageCollector::new("reply");
    let mut after: Option<String> = None;
    loop {
        let response: RepliesResponse = request(
            REPLIES_QUERY,
            RepliesVariables {
                topic_id: topic_id.clone(),
                locale: Some(locale.clone()),
                after: after.take(),
                per_page: FORUM_ADMIN_CURSOR_PAGE_SIZE as i32,
            },
            token.clone(),
            tenant_slug.clone(),
        )
        .await?;
        match collector.push_page(
            response.forum_replies.items,
            response.forum_replies.next_cursor,
        )? {
            Some(cursor) => after = Some(cursor),
            None => return Ok(collector.finish()),
        }
    }
}

pub async fn create_reply(
    token: Option<String>,
    tenant_slug: Option<String>,
    topic_id: String,
    draft: ReplyDraft,
) -> Result<ReplyListItem, ApiError> {
    let response: CreateReplyResponse = request(
        CREATE_REPLY_MUTATION,
        CreateReplyVariables {
            topic_id,
            input: CreateReplyInput {
                locale: draft.locale,
                content: draft.content,
                parent_reply_id: draft.parent_reply_id,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.create_forum_reply)
}

fn create_category_input(draft: CategoryDraft) -> CreateCategoryInput {
    CreateCategoryInput {
        locale: draft.locale,
        name: draft.name,
        slug: draft.slug,
        description: optional_text(draft.description),
        icon: optional_text(draft.icon),
        color: optional_text(draft.color),
        parent_id: None,
        position: Some(draft.position),
        moderated: draft.moderated,
    }
}

fn update_category_input(draft: CategoryDraft) -> UpdateCategoryInput {
    UpdateCategoryInput {
        locale: draft.locale,
        name: Some(draft.name),
        slug: Some(draft.slug),
        description: optional_text(draft.description),
        icon: optional_text(draft.icon),
        color: optional_text(draft.color),
        moderated: Some(draft.moderated),
    }
}

fn create_topic_input(draft: TopicDraft) -> CreateTopicInput {
    CreateTopicInput {
        locale: draft.locale,
        category_id: draft.category_id,
        title: draft.title,
        slug: optional_text(draft.slug),
        body: draft.body,
        metadata: None,
        tags: draft.tags,
        channel_slugs: None,
    }
}

fn update_topic_input(draft: TopicDraft, tags: Option<Vec<String>>) -> UpdateTopicInput {
    UpdateTopicInput {
        locale: draft.locale,
        expected_source_revision_id: draft.expected_source_revision_id,
        remove_quote_revision_ids: draft.remove_quote_revision_ids,
        title: Some(draft.title),
        body: Some(draft.body),
        metadata: None,
        tags,
        channel_slugs: None,
    }
}

fn optional_text(value: String) -> Option<String> {
    normalize_ui_text(value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_and_reply_queries_request_cursor_metadata() {
        assert!(TOPICS_QUERY.contains("after: $after"));
        assert!(TOPICS_QUERY.contains("nextCursor"));
        assert!(REPLIES_QUERY.contains("after: $after"));
        assert!(REPLIES_QUERY.contains("nextCursor"));
    }

    #[test]
    fn category_create_preserves_the_initial_owner_position() {
        let input = create_category_input(CategoryDraft {
            locale: "en".into(),
            name: "General".into(),
            slug: "general".into(),
            description: String::new(),
            icon: String::new(),
            color: String::new(),
            position: 7,
            moderated: false,
        });
        assert_eq!(input.position, Some(7));
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CategoryVisuals {
    pub tenant_id: String,
    pub category_id: String,
    pub image_media_id: Option<String>,
    pub cover_media_id: Option<String>,
    pub revision: String,
    pub can_edit: bool,
    pub can_choose: bool,
    pub can_preview: bool,
}

pub async fn category_visuals(
    token: Option<String>,
    tenant_slug: Option<String>,
    category_id: String,
    write: Option<(String, Option<String>, Option<String>)>,
) -> Result<CategoryVisuals, ApiError> {
    #[derive(Deserialize)]
    struct Response {
        #[serde(alias = "forumCategoryVisuals", alias = "setForumCategoryVisuals")]
        value: CategoryVisuals,
    }
    let (query, variables) = match &write {
        Some((revision, image, cover)) => (
            "mutation SetForumCategoryVisuals($categoryId: UUID!, $input: SetForumCategoryVisualsInput!) { setForumCategoryVisuals(categoryId: $categoryId, input: $input) { tenantId categoryId imageMediaId coverMediaId revision canEdit canChoose canPreview } }",
            serde_json::json!({"categoryId": category_id, "input": {"expectedRevision": revision, "imageMediaId": image, "coverMediaId": cover}}),
        ),
        None => (
            "query ForumCategoryVisuals($categoryId: UUID!) { forumCategoryVisuals(categoryId: $categoryId) { tenantId categoryId imageMediaId coverMediaId revision canEdit canChoose canPreview } }",
            serde_json::json!({ "categoryId": category_id }),
        ),
    };
    let response: Response = request(query, variables, token, tenant_slug).await?;
    if response.value.category_id != category_id
        || response
            .value
            .revision
            .parse::<i64>()
            .ok()
            .is_none_or(|r| r < 0)
    {
        return Err("Invalid category presentation receipt".into());
    }
    if let Some((_, image, cover)) = write
        && (response.value.image_media_id != image || response.value.cover_media_id != cover)
    {
        return Err("Category presentation saved state could not be confirmed".into());
    }
    Ok(response.value)
}
