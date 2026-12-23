use rustok_graphql::{GraphqlHttpError, GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt::{Display, Formatter},
};

use crate::model::{
    ForumCategoryConnection, ForumMemberCard, ForumReplyPage, ForumTopicDetail, ForumTopicPage,
    MAX_STOREFRONT_FORUM_CATEGORY_TREE_NODES, StorefrontForumData, StorefrontForumQuoteContent,
    StorefrontForumQuoteTargetKind, bounded_forum_read_limit,
};

use super::{ForumAuth, StorefrontForumBulkReadResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(_) => f.write_str("Forum GraphQL request failed"),
            Self::ServerFn(_) => f.write_str("Forum server request failed"),
        }
    }
}

impl std::error::Error for ApiError {}

const STOREFRONT_FORUM_CATEGORY_TREE_QUERY: &str = "query StorefrontForumCategoryTree($tenantId: UUID, $locale: String) { forumStorefrontCategoryTree(tenantId: $tenantId, locale: $locale) { totalNodes roots { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount children { id parentId effectiveLocale name slug description icon color imageUrl coverUrl topicCount replyCount } } } } } } } } } } } } } } } } } } }";
const STOREFRONT_FORUM_AUDIENCE_TOPICS_QUERY: &str = "query StorefrontForumAudienceTopics($tenantId: UUID, $categoryId: UUID, $locale: String, $after: String, $perPage: Int, $search: String, $order: ForumTopicListOrder, $solvedOnly: Boolean!, $tagId: UUID) { forumStorefrontAudienceTopics(tenantId: $tenantId, categoryId: $categoryId, locale: $locale, after: $after, perPage: $perPage, search: $search, order: $order, solvedOnly: $solvedOnly, tagId: $tagId) { nextCursor items { id coverUrl effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt solutionReplyId voteScore tagTerms { id name } } } }";
const STOREFRONT_FORUM_UNREAD_TOPICS_QUERY: &str = "query StorefrontForumUnreadTopics($tenantId: UUID, $categoryId: UUID, $locale: String, $after: String, $limit: Int, $search: String, $order: ForumTopicListOrder, $solvedOnly: Boolean!, $tagId: UUID, $unreadOnly: Boolean!) { forumStorefrontUnreadTopics(tenantId: $tenantId, categoryId: $categoryId, locale: $locale, after: $after, limit: $limit, unreadOnly: $unreadOnly, search: $search, order: $order, solvedOnly: $solvedOnly, tagId: $tagId) { nextCursor items { id coverUrl effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt readStateExplicit lastReadPosition lastReadRevision unreadCount hasUnreadTopicRevision isUnread solutionReplyId tagTerms { id name } } } }";
const STOREFRONT_FORUM_TOPIC_QUERY: &str = "query StorefrontForumTopic($tenantId: UUID, $id: UUID!, $locale: String) { forumStorefrontAudienceTopic(tenantId: $tenantId, id: $id, locale: $locale) { id quoteRevisionId savedQuotes { targetKind targetId revisionId locale } effectiveLocale availableLocales categoryId authorId title slug body { document html } bodyPlainText status tagTerms { id name } isPinned isLocked replyCount solutionReplyId canManageSolution createdAt updatedAt canManageCover coverUrl } }";
const STOREFRONT_FORUM_REPLIES_QUERY: &str = "query StorefrontForumReplies($tenantId: UUID, $topicId: UUID!, $locale: String, $after: String, $perPage: Int) { forumStorefrontReplies(tenantId: $tenantId, topicId: $topicId, locale: $locale, after: $after, perPage: $perPage) { nextCursor items { id quoteRevisionId savedQuotes { targetKind targetId revisionId locale } effectiveLocale topicId authorId content { document html } contentPlainText status parentReplyId isSolution createdAt updatedAt } } }";
const STOREFRONT_FORUM_MEMBER_CARDS_QUERY: &str = "query StorefrontForumMemberCards($userIds: [UUID!]!, $locale: String) { forumMemberCards(userIds: $userIds, locale: $locale) { userId avatarUrl profile { userId handle displayName tags avatarMediaId preferredLocale } forumStats { topicCount replyCount solutionCount } } }";
const MARK_FORUM_SOLUTION: &str = "mutation StorefrontAcceptForumAnswer($topicId: UUID!, $replyId: UUID!) { applied: markForumTopicSolution(topicId: $topicId, replyId: $replyId) }";
const CLEAR_FORUM_SOLUTION: &str = "mutation StorefrontRemoveForumAnswer($topicId: UUID!, $replyId: UUID!) { applied: clearForumTopicSolution(topicId: $topicId, expectedReplyId: $replyId) }";
const MARK_STOREFRONT_FORUM_TOPIC_READ_MUTATION: &str = "mutation MarkStorefrontForumTopicRead($tenantId: UUID, $topicId: UUID!, $locale: String) { markForumStorefrontTopicRead(tenantId: $tenantId, topicId: $topicId, locale: $locale) { topicId } }";
const MARK_STOREFRONT_FORUM_CATEGORY_READ_MUTATION: &str = "mutation MarkStorefrontForumCategoryRead($tenantId: UUID, $categoryId: UUID!, $input: MarkForumTopicsReadBatchGraphqlInput, $locale: String) { markForumStorefrontCategoryRead(tenantId: $tenantId, categoryId: $categoryId, input: $input, locale: $locale) { processed nextCursor hasMore snapshotAt } }";
const MARK_ALL_STOREFRONT_FORUM_TOPICS_READ_MUTATION: &str = "mutation MarkAllStorefrontForumTopicsRead($tenantId: UUID, $input: MarkForumTopicsReadBatchGraphqlInput, $locale: String) { markAllForumStorefrontTopicsRead(tenantId: $tenantId, input: $input, locale: $locale) { processed nextCursor hasMore snapshotAt } }";

#[derive(Debug, Deserialize)]
struct StorefrontForumCategoryTreeResponse {
    #[serde(rename = "forumStorefrontCategoryTree")]
    forum_storefront_category_tree: StorefrontForumCategoryTree,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorefrontForumCategoryTree {
    total_nodes: i32,
    roots: Vec<StorefrontForumCategoryTreeNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorefrontForumCategoryTreeNode {
    id: String,
    parent_id: Option<String>,
    effective_locale: String,
    name: String,
    slug: String,
    description: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    #[serde(default)]
    image_url: Option<String>,
    #[serde(default)]
    cover_url: Option<String>,
    topic_count: i32,
    reply_count: i32,
    #[serde(default)]
    children: Vec<StorefrontForumCategoryTreeNode>,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumAudienceTopicsResponse {
    #[serde(rename = "forumStorefrontAudienceTopics")]
    forum_storefront_audience_topics: ForumTopicPage,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumUnreadTopicsResponse {
    #[serde(rename = "forumStorefrontUnreadTopics")]
    forum_storefront_unread_topics: ForumTopicPage,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumTopicResponse {
    #[serde(rename = "forumStorefrontAudienceTopic")]
    forum_storefront_topic: Option<ForumTopicDetail>,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumRepliesResponse {
    #[serde(rename = "forumStorefrontReplies")]
    forum_storefront_replies: ForumReplyPage,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumMemberCardsResponse {
    #[serde(rename = "forumMemberCards")]
    forum_member_cards: Vec<ForumMemberCard>,
}

#[derive(Debug, Deserialize)]
struct MarkStorefrontForumTopicReadResponse {
    #[serde(rename = "markForumStorefrontTopicRead")]
    mark_forum_storefront_topic_read: MarkStorefrontForumTopicReadPayload,
}

#[derive(Debug, Deserialize)]
struct MarkStorefrontForumTopicReadPayload {
    #[serde(rename = "topicId")]
    topic_id: String,
}

#[derive(Debug, Deserialize)]
struct MarkStorefrontForumCategoryReadResponse {
    #[serde(rename = "markForumStorefrontCategoryRead")]
    result: StorefrontForumBulkReadResult,
}

#[derive(Debug, Deserialize)]
struct MarkAllStorefrontForumTopicsReadResponse {
    #[serde(rename = "markAllForumStorefrontTopicsRead")]
    result: StorefrontForumBulkReadResult,
}

#[derive(Debug, Serialize)]
struct CategoryTreeVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct TopicsVariables {
    search: Option<String>,
    #[serde(rename = "tagId", skip_serializing_if = "Option::is_none")]
    tag_id: Option<uuid::Uuid>,
    order: crate::model::ForumTopicFeedOrder,
    #[serde(rename = "solvedOnly")]
    solved_only: bool,
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "categoryId")]
    category_id: Option<String>,
    locale: Option<String>,
    after: Option<String>,
    /// `None` lets the owner apply the tenant's `topics_per_page` setting.
    #[serde(rename = "perPage")]
    per_page: Option<i32>,
}

#[derive(Debug, Serialize)]
struct UnreadTopicsVariables {
    #[serde(flatten)]
    selection: crate::model::ForumTopicSelection,
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "categoryId")]
    category_id: Option<String>,
    locale: Option<String>,
    after: Option<String>,
    /// `None` lets the owner apply the tenant's `topics_per_page` setting.
    limit: Option<i32>,
}

#[derive(Debug, Serialize)]
struct TopicVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    id: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct RepliesVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "topicId")]
    topic_id: String,
    locale: Option<String>,
    after: Option<String>,
    /// `None` lets the owner apply the tenant's `replies_per_page` setting.
    #[serde(rename = "perPage")]
    per_page: Option<i32>,
}

#[derive(Debug, Serialize)]
struct MemberCardsVariables {
    #[serde(rename = "userIds")]
    user_ids: Vec<String>,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct MarkTopicReadVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "topicId")]
    topic_id: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct BulkReadInput {
    cursor: Option<String>,
    limit: Option<i32>,
}

#[derive(Debug, Serialize)]
struct MarkCategoryReadVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "categoryId")]
    category_id: String,
    input: BulkReadInput,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct MarkAllReadVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    input: BulkReadInput,
    locale: Option<String>,
}

fn configured_tenant_slug() -> Option<String> {
    [
        "RUSTOK_TENANT_SLUG",
        "NEXT_PUBLIC_TENANT_SLUG",
        "NEXT_PUBLIC_DEFAULT_TENANT_SLUG",
    ]
    .into_iter()
    .find_map(|key| {
        std::env::var(key).ok().and_then(|value| {
            let value = value.trim().to_string();
            (!value.is_empty()).then_some(value)
        })
    })
}

async fn request_raw<V, T>(
    scope: Option<ForumAuth>,
    query: &str,
    variables: V,
) -> Result<T, GraphqlHttpError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    if let Some(scope) = scope {
        let (token, tenant) = scope
            .credentials()
            .map_err(|_| GraphqlHttpError::Unauthorized)?;
        let response = rustok_graphql::execute_without_redirects_metadata(
            &graphql_url(),
            GraphqlRequest::new(query, Some(variables)),
            token,
            tenant.or_else(configured_tenant_slug),
            None,
        )
        .await;
        if !scope.current() {
            return Err(GraphqlHttpError::Unauthorized);
        }
        return response.map_err(|error| error.error);
    }
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        None,
        configured_tenant_slug(),
        None,
    )
    .await
}

pub(super) async fn request<V, T>(
    scope: Option<ForumAuth>,
    query: &str,
    variables: V,
) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    request_raw(scope, query, variables)
        .await
        .map_err(|error| ApiError::Graphql(error.to_string()))
}

/// Convert the bounded audience-filtered tree into the flat rail/composer projection.
/// The owner enforces node/depth limits and audience visibility; this adapter verifies
/// completeness and identity uniqueness before exposing the category list.
fn category_tree_to_connection(
    tree: StorefrontForumCategoryTree,
) -> Result<ForumCategoryConnection, ApiError> {
    let total = usize::try_from(tree.total_nodes).map_err(|_| {
        ApiError::Graphql("Forum category tree returned an invalid node count".into())
    })?;
    if total > MAX_STOREFRONT_FORUM_CATEGORY_TREE_NODES {
        return Err(ApiError::Graphql(
            "Forum category tree exceeded the owner node limit".into(),
        ));
    }

    let mut items = Vec::with_capacity(total);
    let mut seen = HashSet::with_capacity(total);
    flatten_category_tree_nodes(tree.roots, &mut items, &mut seen)?;
    if items.len() != total {
        return Err(ApiError::Graphql(
            "Forum category tree response is incomplete".into(),
        ));
    }

    Ok(ForumCategoryConnection {
        items,
        total: total as u64,
    })
}

fn flatten_category_tree_nodes(
    nodes: Vec<StorefrontForumCategoryTreeNode>,
    output: &mut Vec<crate::model::ForumCategoryListItem>,
    seen: &mut HashSet<String>,
) -> Result<(), ApiError> {
    for node in nodes {
        if !seen.insert(node.id.clone()) {
            return Err(ApiError::Graphql(
                "Forum category tree contains a duplicate category".into(),
            ));
        }
        let children = node.children;
        output.push(crate::model::ForumCategoryListItem {
            id: node.id,
            effective_locale: node.effective_locale,
            name: node.name,
            slug: node.slug,
            description: node.description,
            icon: node.icon,
            image_url: node.image_url,
            cover_url: node.cover_url,
            color: node
                .color
                .and_then(|value| rustok_ui_core::normalize_css_hex_color(value.as_str())),
            parent_id: node.parent_id,
            topic_count: node.topic_count,
            reply_count: node.reply_count,
        });
        flatten_category_tree_nodes(children, output, seen)?;
    }
    Ok(())
}

/// Whether a personalized storefront query failed only because the caller cannot see
/// the personalization surface at all: no session, or none of the Forum topic read
/// permissions these queries require. In that case the storefront may still show the
/// audience feed. Every other failure — an unrelated permission denial, a network,
/// HTTP, persistence, or domain error — must surface instead of silently swapping the
/// dataset the caller asked for. The denials are matched exactly against the messages
/// the Forum storefront resolvers emit (`forum_topics:list`, `forum_topics:read`, and
/// the member-card variant); renaming one of those owner messages has to update this
/// list in the same change.
fn personalization_unavailable(error: &GraphqlHttpError) -> bool {
    match error {
        GraphqlHttpError::Unauthorized => true,
        GraphqlHttpError::Graphql(message) => {
            message == "Authentication required"
                || message == "Permission denied: forum_topics:list required"
                || message == "Permission denied: forum_topics:read required"
                || message == "Permission denied: forum_topics:read required for member cards"
        }
        GraphqlHttpError::Network | GraphqlHttpError::Http(_) => false,
    }
}

pub async fn fetch_storefront_forum_graphql(
    scope: Option<ForumAuth>,
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
) -> Result<StorefrontForumData, ApiError> {
    let category_tree_response: StorefrontForumCategoryTreeResponse = request(
        scope,
        STOREFRONT_FORUM_CATEGORY_TREE_QUERY,
        CategoryTreeVariables {
            tenant_id: None,
            locale: locale.clone(),
        },
    )
    .await?;
    let categories =
        category_tree_to_connection(category_tree_response.forum_storefront_category_tree)?;

    let mut selected_topic = if let Some(topic_id) = selected_topic_id.clone() {
        let response: StorefrontForumTopicResponse = request(
            scope,
            STOREFRONT_FORUM_TOPIC_QUERY,
            TopicVariables {
                tenant_id: None,
                id: topic_id,
                locale: locale.clone(),
            },
        )
        .await?;
        response.forum_storefront_topic
    } else {
        None
    };

    let resolved_category_id = selected_category_id
        .or_else(|| {
            selected_topic
                .as_ref()
                .map(|topic| topic.category_id.clone())
        })
        .or_else(|| {
            if selection.has_explicit_filter() {
                None
            } else {
                categories.items.first().map(|item| item.id.clone())
            }
        });

    let personalized = request_raw::<_, StorefrontForumUnreadTopicsResponse>(
        scope,
        STOREFRONT_FORUM_UNREAD_TOPICS_QUERY,
        UnreadTopicsVariables {
            selection: selection.clone(),
            tenant_id: None,
            category_id: resolved_category_id.clone(),
            locale: locale.clone(),
            after: None,
            limit: None,
        },
    )
    .await;
    let (topics, read_state_available) = match personalized {
        Ok(response) => (response.forum_storefront_unread_topics, true),
        Err(error) if !selection.unread_only && personalization_unavailable(&error) => {
            let response: StorefrontForumAudienceTopicsResponse = request(
                scope,
                STOREFRONT_FORUM_AUDIENCE_TOPICS_QUERY,
                TopicsVariables {
                    search: selection.search.clone(),
                    tag_id: selection.tag_id,
                    order: selection.order,
                    solved_only: selection.solved_only,
                    tenant_id: None,
                    category_id: resolved_category_id.clone(),
                    locale: locale.clone(),
                    after: None,
                    per_page: None,
                },
            )
            .await?;
            (response.forum_storefront_audience_topics, false)
        }
        Err(error) => return Err(ApiError::Graphql(error.to_string())),
    };

    let resolved_topic_id = selected_topic_id.or_else(|| {
        if selection.has_explicit_filter() {
            None
        } else {
            topics.items.first().map(|item| item.id.clone())
        }
    });

    if selected_topic.is_none()
        && let Some(topic_id) = resolved_topic_id.clone()
    {
        let response: StorefrontForumTopicResponse = request(
            scope,
            STOREFRONT_FORUM_TOPIC_QUERY,
            TopicVariables {
                tenant_id: None,
                id: topic_id,
                locale: locale.clone(),
            },
        )
        .await?;
        selected_topic = response.forum_storefront_topic;
    }

    let replies = if selected_topic.is_some()
        && let Some(topic_id) = resolved_topic_id.clone()
    {
        let response: StorefrontForumRepliesResponse = request(
            scope,
            STOREFRONT_FORUM_REPLIES_QUERY,
            RepliesVariables {
                tenant_id: None,
                topic_id,
                locale: locale.clone(),
                after: None,
                per_page: None,
            },
        )
        .await?;
        response.forum_storefront_replies
    } else {
        empty_replies()
    };

    let member_cards =
        load_storefront_member_cards(scope, &topics, selected_topic.as_ref(), &replies, locale)
            .await?;

    Ok(StorefrontForumData {
        topic_selection: selection,
        categories,
        topics,
        selected_category_id: resolved_category_id,
        selected_topic_id: resolved_topic_id,
        selected_topic,
        replies,
        member_cards,
        read_state_available,
    })
}

/// One more page of the topic list this surface already holds.
///
/// `read_state_available` selects the variant whose cursor the surface is holding: the unread-aware
/// storefront query or the public audience query. The page size stays omitted so the owner applies
/// the tenant setting that produced the first page.
pub async fn fetch_storefront_forum_topic_page_graphql(
    scope: Option<ForumAuth>,
    selected_category_id: Option<String>,
    after: String,
    locale: Option<String>,
    read_state_available: bool,
    selection: crate::model::ForumTopicSelection,
) -> Result<ForumTopicPage, ApiError> {
    if selection.unread_only && !read_state_available {
        return Err(ApiError::Graphql(
            "Forum read state is unavailable for this principal".into(),
        ));
    }
    if read_state_available {
        let response: StorefrontForumUnreadTopicsResponse = request(
            scope,
            STOREFRONT_FORUM_UNREAD_TOPICS_QUERY,
            UnreadTopicsVariables {
                selection: selection.clone(),
                tenant_id: None,
                category_id: selected_category_id,
                locale: locale.clone(),
                after: Some(after),
                limit: None,
            },
        )
        .await?;
        return Ok(response.forum_storefront_unread_topics);
    }
    let response: StorefrontForumAudienceTopicsResponse = request(
        scope,
        STOREFRONT_FORUM_AUDIENCE_TOPICS_QUERY,
        TopicsVariables {
            search: selection.search.clone(),
            tag_id: selection.tag_id,
            order: selection.order,
            solved_only: selection.solved_only,
            tenant_id: None,
            category_id: selected_category_id,
            locale: locale.clone(),
            after: Some(after),
            per_page: None,
        },
    )
    .await?;
    Ok(response.forum_storefront_audience_topics)
}

/// One more page of thread replies, on the same owner query as the first page.
pub async fn fetch_storefront_forum_reply_page_graphql(
    scope: Option<ForumAuth>,
    topic_id: String,
    after: String,
    locale: Option<String>,
) -> Result<ForumReplyPage, ApiError> {
    let response: StorefrontForumRepliesResponse = request(
        scope,
        STOREFRONT_FORUM_REPLIES_QUERY,
        RepliesVariables {
            tenant_id: None,
            topic_id,
            locale: locale.clone(),
            after: Some(after),
            per_page: None,
        },
    )
    .await?;
    Ok(response.forum_storefront_replies)
}

async fn load_storefront_member_cards(
    scope: Option<ForumAuth>,
    topics: &ForumTopicPage,
    selected_topic: Option<&ForumTopicDetail>,
    replies: &ForumReplyPage,
    locale: Option<String>,
) -> Result<Vec<ForumMemberCard>, ApiError> {
    let user_ids = storefront_author_ids(topics, selected_topic, replies);
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }

    match request_raw::<_, StorefrontForumMemberCardsResponse>(
        scope,
        STOREFRONT_FORUM_MEMBER_CARDS_QUERY,
        MemberCardsVariables { user_ids, locale },
    )
    .await
    {
        Ok(response) => Ok(response.forum_member_cards),
        Err(error) if personalization_unavailable(&error) => Ok(Vec::new()),
        Err(error) => Err(ApiError::Graphql(error.to_string())),
    }
}

fn storefront_author_ids(
    topics: &ForumTopicPage,
    selected_topic: Option<&ForumTopicDetail>,
    replies: &ForumReplyPage,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut user_ids = Vec::new();

    for author_id in topics
        .items
        .iter()
        .filter_map(|topic| topic.author_id.as_ref())
        .chain(selected_topic.and_then(|topic| topic.author_id.as_ref()))
        .chain(
            replies
                .items
                .iter()
                .filter_map(|reply| reply.author_id.as_ref()),
        )
    {
        if seen.insert(author_id.clone()) {
            user_ids.push(author_id.clone());
        }
    }
    user_ids
}

pub async fn mark_storefront_topic_read_graphql(
    scope: Option<ForumAuth>,
    topic_id: String,
    locale: Option<String>,
) -> Result<(), ApiError> {
    let response: MarkStorefrontForumTopicReadResponse = request(
        scope,
        MARK_STOREFRONT_FORUM_TOPIC_READ_MUTATION,
        MarkTopicReadVariables {
            tenant_id: None,
            topic_id: topic_id.clone(),
            locale,
        },
    )
    .await?;
    if response.mark_forum_storefront_topic_read.topic_id != topic_id {
        return Err(ApiError::Graphql(
            "Forum topic read mutation returned a mismatched topic identity".to_string(),
        ));
    }
    Ok(())
}

pub async fn mark_storefront_category_read_graphql(
    category_id: String,
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<StorefrontForumBulkReadResult, ApiError> {
    let response: MarkStorefrontForumCategoryReadResponse = request(
        None,
        MARK_STOREFRONT_FORUM_CATEGORY_READ_MUTATION,
        MarkCategoryReadVariables {
            tenant_id: None,
            category_id,
            input: BulkReadInput {
                cursor,
                limit: graphql_bulk_limit(limit)?,
            },
            locale,
        },
    )
    .await?;
    Ok(response.result)
}

pub async fn mark_all_storefront_topics_read_graphql(
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<StorefrontForumBulkReadResult, ApiError> {
    let response: MarkAllStorefrontForumTopicsReadResponse = request(
        None,
        MARK_ALL_STOREFRONT_FORUM_TOPICS_READ_MUTATION,
        MarkAllReadVariables {
            tenant_id: None,
            input: BulkReadInput {
                cursor,
                limit: graphql_bulk_limit(limit)?,
            },
            locale,
        },
    )
    .await?;
    Ok(response.result)
}

fn graphql_bulk_limit(limit: Option<u64>) -> Result<Option<i32>, ApiError> {
    limit
        .map(|value| {
            let clamped = bounded_forum_read_limit(Some(value));
            i32::try_from(clamped).map_err(|_| {
                ApiError::Graphql("Forum bulk read limit exceeds GraphQL Int range".to_string())
            })
        })
        .transpose()
}

fn empty_replies() -> ForumReplyPage {
    ForumReplyPage {
        items: Vec::new(),
        next_cursor: None,
    }
}

#[cfg(test)]
mod tests {
    use rustok_graphql::GraphqlHttpError;

    use super::{ApiError, personalization_unavailable};

    #[test]
    fn storefront_transport_errors_redact_public_display_but_keep_debug_detail() {
        let secret = "https://internal.example/api/graphql: database password=private";
        for (error, expected) in [
            (
                ApiError::Graphql(secret.to_string()),
                "Forum GraphQL request failed",
            ),
            (
                ApiError::ServerFn(secret.to_string()),
                "Forum server request failed",
            ),
        ] {
            let display = error.to_string();
            assert_eq!(display, expected);
            assert!(!display.contains(secret));
            assert!(format!("{error:?}").contains(secret));
        }
    }

    #[test]
    fn personalization_degrades_only_for_explicit_auth_failures() {
        assert!(personalization_unavailable(&GraphqlHttpError::Unauthorized));
        assert!(personalization_unavailable(&GraphqlHttpError::Graphql(
            "Authentication required".to_string()
        )));
        assert!(personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: forum_topics:list required".to_string()
        )));
        assert!(personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: forum_topics:read required".to_string()
        )));
        assert!(personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: forum_topics:read required for member cards".to_string()
        )));
        assert!(!personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: forum_topics:moderate required".to_string()
        )));
        assert!(!personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: forum_replies:create required".to_string()
        )));
        assert!(!personalization_unavailable(&GraphqlHttpError::Graphql(
            "Permission denied: something else".to_string()
        )));
        assert!(!personalization_unavailable(&GraphqlHttpError::Network));
        assert!(!personalization_unavailable(&GraphqlHttpError::Http(
            "500".to_string()
        )));
    }
}

use crate::model::StorefrontForumCategoryRouteResolution;

const STOREFRONT_FORUM_CATEGORY_ROUTE_QUERY: &str = "query StorefrontForumCategoryRoute($tenantId: UUID, $locale: String!, $slug: String!) { forumStorefrontCategoryRoute(tenantId: $tenantId, locale: $locale, slug: $slug) { requestedLocale requestedSlug disposition canonical { categoryId locale slug path } } }";

#[derive(Debug, Deserialize)]
struct StorefrontForumCategoryRouteResponse {
    #[serde(rename = "forumStorefrontCategoryRoute")]
    forum_storefront_category_route: Option<StorefrontForumCategoryRouteResolution>,
}

#[derive(Debug, Serialize)]
struct StorefrontForumCategoryRouteVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    locale: String,
    slug: String,
}

pub async fn resolve_storefront_category_route_graphql(
    locale: String,
    slug: String,
) -> Result<Option<StorefrontForumCategoryRouteResolution>, ApiError> {
    let response: StorefrontForumCategoryRouteResponse = request(
        None,
        STOREFRONT_FORUM_CATEGORY_ROUTE_QUERY,
        StorefrontForumCategoryRouteVariables {
            tenant_id: None,
            locale,
            slug,
        },
    )
    .await?;
    Ok(response.forum_storefront_category_route)
}

use crate::model::StorefrontForumTopicRouteResolution;

const STOREFRONT_FORUM_TOPIC_ROUTE_QUERY: &str = "query StorefrontForumTopicRouteDecision($tenantId: UUID, $locale: String!, $shortId: String!, $slug: String!) { forumStorefrontTopicRouteDecision(tenantId: $tenantId, locale: $locale, shortId: $shortId, slug: $slug) { requestedLocale requestedShortId requestedSlug disposition canonical { topicId locale shortId slug path } } }";

#[derive(Debug, Deserialize)]
struct StorefrontForumTopicRouteResponse {
    #[serde(rename = "forumStorefrontTopicRouteDecision")]
    forum_storefront_topic_route_decision: Option<StorefrontForumTopicRouteResolution>,
}

#[derive(Debug, Serialize)]
struct StorefrontForumTopicRouteVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    locale: String,
    #[serde(rename = "shortId")]
    short_id: String,
    slug: String,
}

pub async fn resolve_storefront_topic_route_graphql(
    locale: String,
    short_id: String,
    slug: String,
) -> Result<Option<StorefrontForumTopicRouteResolution>, ApiError> {
    let response: StorefrontForumTopicRouteResponse = request(
        None,
        STOREFRONT_FORUM_TOPIC_ROUTE_QUERY,
        StorefrontForumTopicRouteVariables {
            tenant_id: None,
            locale,
            short_id,
            slug,
        },
    )
    .await?;
    Ok(response.forum_storefront_topic_route_decision)
}

const STOREFRONT_FORUM_QUOTE_CONTENT_QUERY: &str = "query StorefrontForumQuoteContent($tenantId: UUID, $targetKind: GqlForumQuoteTargetKind!, $targetId: UUID!, $revisionId: String!, $locale: String!) { forumQuoteContent(tenantId: $tenantId, targetKind: $targetKind, targetId: $targetId, revisionId: $revisionId, locale: $locale) { targetKind targetId revisionId snapshotId locale title content contentHtml contentPlainText } }";
const STOREFRONT_FORUM_QUOTE_CONTENT_OWNER_QUERY: &str = "query StorefrontForumQuoteContentOwner($tenantId: UUID, $targetKind: GqlForumQuoteTargetKind!, $targetId: UUID!, $revisionId: String!, $locale: String!) { forumQuoteContentOwner(tenantId: $tenantId, targetKind: $targetKind, targetId: $targetId, revisionId: $revisionId, locale: $locale) { targetKind targetId revisionId snapshotId locale title content contentHtml contentPlainText } }";

#[derive(Debug, Serialize)]
struct QuoteContentVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "targetKind")]
    target_kind: StorefrontForumQuoteTargetKind,
    #[serde(rename = "targetId")]
    target_id: String,
    #[serde(rename = "revisionId")]
    revision_id: String,
    locale: String,
}

#[derive(Debug, Deserialize)]
struct QuoteContentResponse {
    #[serde(rename = "forumQuoteContent")]
    quote: Option<StorefrontForumQuoteContent>,
}

#[derive(Debug, Deserialize)]
struct OwnerQuoteContentResponse {
    #[serde(rename = "forumQuoteContentOwner")]
    quote: Option<StorefrontForumQuoteContent>,
}

pub async fn fetch_storefront_quote_content_graphql(
    scope: Option<ForumAuth>,
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ApiError> {
    let response: QuoteContentResponse = request(
        scope,
        STOREFRONT_FORUM_QUOTE_CONTENT_QUERY,
        QuoteContentVariables {
            tenant_id: None,
            target_kind,
            target_id,
            revision_id: revision_id.to_string(),
            locale,
        },
    )
    .await?;
    Ok(response.quote)
}

pub async fn fetch_storefront_quote_content_owner_graphql(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ApiError> {
    let response: OwnerQuoteContentResponse = request(
        None,
        STOREFRONT_FORUM_QUOTE_CONTENT_OWNER_QUERY,
        QuoteContentVariables {
            tenant_id: None,
            target_kind,
            target_id,
            revision_id: revision_id.to_string(),
            locale,
        },
    )
    .await?;
    Ok(response.quote)
}

const STOREFRONT_FORUM_TOPIC_CURRENT_REVISION_QUERY: &str = "query StorefrontForumTopicCurrentRevision($tenantId: UUID, $id: UUID!, $locale: String) { forumStorefrontTopicCurrentRevision(tenantId: $tenantId, id: $id, locale: $locale) }";
const STOREFRONT_FORUM_REPLY_CURRENT_REVISION_QUERY: &str = "query StorefrontForumReplyCurrentRevision($tenantId: UUID, $id: UUID!, $locale: String) { forumStorefrontReplyCurrentRevision(tenantId: $tenantId, id: $id, locale: $locale) }";
const REPORT_STOREFRONT_FORUM_TOPIC_MUTATION: &str = "mutation ReportStorefrontForumTopic($tenantId: UUID, $topicId: UUID!, $reasonCode: String!, $locale: String) { reportForumTopic(tenantId: $tenantId, topicId: $topicId, reasonCode: $reasonCode, locale: $locale) }";
const REPORT_STOREFRONT_FORUM_REPLY_MUTATION: &str = "mutation ReportStorefrontForumReply($tenantId: UUID, $replyId: UUID!, $reasonCode: String!, $locale: String) { reportForumReply(tenantId: $tenantId, replyId: $replyId, reasonCode: $reasonCode, locale: $locale) }";

#[derive(Debug, Serialize)]
struct StorefrontForumRevisionVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    id: String,
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumTopicCurrentRevisionResponse {
    #[serde(rename = "forumStorefrontTopicCurrentRevision")]
    revision: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StorefrontForumReplyCurrentRevisionResponse {
    #[serde(rename = "forumStorefrontReplyCurrentRevision")]
    revision: Option<String>,
}

pub async fn fetch_storefront_topic_current_revision_graphql(
    topic_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ApiError> {
    let response: StorefrontForumTopicCurrentRevisionResponse = request(
        None,
        STOREFRONT_FORUM_TOPIC_CURRENT_REVISION_QUERY,
        StorefrontForumRevisionVariables {
            tenant_id: None,
            id: topic_id,
            locale,
        },
    )
    .await?;
    Ok(response.revision)
}

pub async fn fetch_storefront_reply_current_revision_graphql(
    reply_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ApiError> {
    let response: StorefrontForumReplyCurrentRevisionResponse = request(
        None,
        STOREFRONT_FORUM_REPLY_CURRENT_REVISION_QUERY,
        StorefrontForumRevisionVariables {
            tenant_id: None,
            id: reply_id,
            locale,
        },
    )
    .await?;
    Ok(response.revision)
}

#[derive(Debug, Serialize)]
struct ReportTopicVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "topicId")]
    topic_id: String,
    #[serde(rename = "reasonCode")]
    reason_code: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct ReportReplyVariables {
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "replyId")]
    reply_id: String,
    #[serde(rename = "reasonCode")]
    reason_code: String,
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReportTopicResponse {
    #[serde(rename = "reportForumTopic")]
    report_id: String,
}

#[derive(Debug, Deserialize)]
struct ReportReplyResponse {
    #[serde(rename = "reportForumReply")]
    report_id: String,
}

pub async fn report_storefront_topic_graphql(
    scope: Option<ForumAuth>,
    topic_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ApiError> {
    let response: ReportTopicResponse = request(
        scope,
        REPORT_STOREFRONT_FORUM_TOPIC_MUTATION,
        ReportTopicVariables {
            tenant_id: None,
            topic_id,
            reason_code,
            locale,
        },
    )
    .await?;
    Ok(response.report_id)
}

pub(super) async fn change_storefront_topic_solution_graphql(
    scope: ForumAuth,
    topic_id: String,
    reply_id: String,
    clear: bool,
) -> Result<bool, ApiError> {
    #[derive(Deserialize)]
    struct Outcome {
        applied: bool,
    }

    let response: Outcome = request(
        Some(scope),
        if clear {
            CLEAR_FORUM_SOLUTION
        } else {
            MARK_FORUM_SOLUTION
        },
        serde_json::json!({ "topicId": topic_id, "replyId": reply_id }),
    )
    .await?;
    Ok(response.applied)
}

pub async fn report_storefront_reply_graphql(
    scope: Option<ForumAuth>,
    reply_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ApiError> {
    let response: ReportReplyResponse = request(
        scope,
        REPORT_STOREFRONT_FORUM_REPLY_MUTATION,
        ReportReplyVariables {
            tenant_id: None,
            reply_id,
            reason_code,
            locale,
        },
    )
    .await?;
    Ok(response.report_id)
}

#[cfg(test)]
mod revision_tests {
    use super::{
        STOREFRONT_FORUM_REPLIES_QUERY, STOREFRONT_FORUM_REPLY_CURRENT_REVISION_QUERY,
        STOREFRONT_FORUM_TOPIC_CURRENT_REVISION_QUERY,
    };

    #[test]
    fn current_revision_queries_stay_generic_forum_owner_facts() {
        for query in [
            STOREFRONT_FORUM_TOPIC_CURRENT_REVISION_QUERY,
            STOREFRONT_FORUM_REPLY_CURRENT_REVISION_QUERY,
        ] {
            assert!(query.contains("CurrentRevision"));
            assert!(!query.to_lowercase().contains("reaction"));
            assert!(!query.contains("actorId"));
        }
    }

    #[test]
    fn quote_revision_query_is_distinct_from_content_revision() {
        assert!(STOREFRONT_FORUM_REPLIES_QUERY.contains("quoteRevisionId"));
        assert!(!STOREFRONT_FORUM_REPLY_CURRENT_REVISION_QUERY.contains("QuoteRevision"));
        assert!(!STOREFRONT_FORUM_REPLIES_QUERY.contains("CurrentRevision"));
        assert!(
            !STOREFRONT_FORUM_REPLIES_QUERY
                .to_lowercase()
                .contains("reaction")
        );
    }
}

#[cfg(test)]
mod category_connection_tests {
    use super::{
        MAX_STOREFRONT_FORUM_CATEGORY_TREE_NODES, STOREFRONT_FORUM_CATEGORY_TREE_QUERY,
        StorefrontForumCategoryTree, StorefrontForumCategoryTreeNode, UnreadTopicsVariables,
        category_tree_to_connection,
    };
    use crate::model::{ForumTopicSelection, MAX_STOREFRONT_FORUM_CATEGORY_TREE_DEPTH};

    #[test]
    fn storefront_tree_query_matches_the_owner_depth_bound() {
        assert_eq!(
            STOREFRONT_FORUM_CATEGORY_TREE_QUERY
                .matches("children {")
                .count(),
            MAX_STOREFRONT_FORUM_CATEGORY_TREE_DEPTH
        );
        assert!(STOREFRONT_FORUM_CATEGORY_TREE_QUERY.contains("forumStorefrontCategoryTree"));
        assert!(STOREFRONT_FORUM_CATEGORY_TREE_QUERY.contains("totalNodes"));
    }

    #[test]
    fn category_tree_decodes_and_flattens_every_nested_visible_category() {
        let tree: StorefrontForumCategoryTree = serde_json::from_value(serde_json::json!({
            "totalNodes": 3,
            "roots": [{
                "id": "root",
                "parentId": null,
                "effectiveLocale": "en",
                "name": "Community",
                "slug": "community",
                "description": null,
                "icon": null,
                "color": "#0ea5e9",
                "topicCount": 1,
                "replyCount": 2,
                "children": [{
                    "id": "child",
                    "parentId": "root",
                    "effectiveLocale": "en",
                    "name": "Guides",
                    "slug": "guides",
                    "description": null,
                    "icon": null,
                    "color": null,
                    "topicCount": 3,
                    "replyCount": 4,
                    "children": [{
                        "id": "leaf",
                        "parentId": "child",
                        "effectiveLocale": "en",
                        "name": "Setup",
                        "slug": "setup",
                        "description": null,
                        "icon": null,
                        "color": null,
                        "topicCount": 5,
                        "replyCount": 6
                    }]
                }]
            }]
        }))
        .unwrap();

        let connection = category_tree_to_connection(tree).unwrap();
        assert_eq!(connection.total, 3);
        assert_eq!(
            connection
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["root", "child", "leaf"]
        );
        assert_eq!(connection.items[2].parent_id.as_deref(), Some("child"));
        assert_eq!(connection.items[0].color.as_deref(), Some("#0ea5e9"));
    }

    #[test]
    fn category_tree_rejects_partial_duplicate_and_over_limit_wire_data() {
        let partial = StorefrontForumCategoryTree {
            total_nodes: 2,
            roots: vec![StorefrontForumCategoryTreeNode {
                id: "root".into(),
                parent_id: None,
                effective_locale: "en".into(),
                name: "Root".into(),
                slug: "root".into(),
                description: None,
                icon: None,
                color: None,
                image_url: None,
                cover_url: None,
                topic_count: 0,
                reply_count: 0,
                children: Vec::new(),
            }],
        };
        assert!(category_tree_to_connection(partial).is_err());

        let duplicate: StorefrontForumCategoryTree = serde_json::from_value(serde_json::json!({
            "totalNodes": 2,
            "roots": [
                { "id":"same", "parentId":null, "effectiveLocale":"en", "name":"A", "slug":"a", "topicCount":0, "replyCount":0 },
                { "id":"same", "parentId":null, "effectiveLocale":"en", "name":"B", "slug":"b", "topicCount":0, "replyCount":0 }
            ]
        })).unwrap();
        assert!(category_tree_to_connection(duplicate).is_err());

        assert!(
            category_tree_to_connection(StorefrontForumCategoryTree {
                total_nodes: MAX_STOREFRONT_FORUM_CATEGORY_TREE_NODES as i32 + 1,
                roots: Vec::new(),
            })
            .is_err()
        );
    }

    #[test]
    fn unread_mode_is_sent_on_initial_and_cursor_requests() {
        for after in [None, Some("owner-cursor".to_string())] {
            let variables = UnreadTopicsVariables {
                selection: ForumTopicSelection {
                    unread_only: true,
                    ..Default::default()
                },
                tenant_id: None,
                category_id: None,
                locale: Some("en".into()),
                after: after.clone(),
                limit: None,
            };
            let wire = serde_json::to_value(variables).unwrap();
            assert_eq!(wire["unreadOnly"], true);
            assert_eq!(wire["after"], serde_json::to_value(after).unwrap());
        }
    }
}

#[cfg(test)]
mod unread_admission_tests {
    use super::*;

    #[tokio::test]
    async fn a_public_cursor_cannot_silently_drop_unread_selection() {
        let result = fetch_storefront_forum_topic_page_graphql(
            None,
            None,
            "public-cursor".into(),
            None,
            false,
            crate::model::ForumTopicSelection {
                unread_only: true,
                ..Default::default()
            },
        )
        .await;
        assert!(
            matches!(result, Err(ApiError::Graphql(ref message)) if message.contains("read state is unavailable"))
        );
    }
}

#[cfg(test)]
mod quote_content_tests {
    use super::{STOREFRONT_FORUM_QUOTE_CONTENT_OWNER_QUERY, STOREFRONT_FORUM_QUOTE_CONTENT_QUERY};
    use crate::model::StorefrontForumQuoteTargetKind;

    #[test]
    fn quote_content_queries_pin_exact_target_revision_and_locale() {
        for query in [
            STOREFRONT_FORUM_QUOTE_CONTENT_QUERY,
            STOREFRONT_FORUM_QUOTE_CONTENT_OWNER_QUERY,
        ] {
            assert!(query.contains("$targetKind: GqlForumQuoteTargetKind!"));
            assert!(query.contains("$revisionId: String!"));
            assert!(query.contains("targetKind: $targetKind"));
            assert!(query.contains("targetId: $targetId"));
            assert!(query.contains("revisionId: $revisionId"));
            assert!(query.contains("locale: $locale"));
            assert!(query.contains("contentPlainText"));
            assert!(!query.to_lowercase().contains("currentbody"));
            assert!(!query.to_lowercase().contains("fallbacklocale"));
        }
    }

    #[test]
    fn quote_target_kind_matches_graphql_enum_vocabulary() {
        assert_eq!(
            serde_json::to_value(StorefrontForumQuoteTargetKind::Topic).unwrap(),
            serde_json::json!("TOPIC")
        );
        assert_eq!(
            serde_json::to_value(StorefrontForumQuoteTargetKind::Reply).unwrap(),
            serde_json::json!("REPLY")
        );
    }
}

pub(super) async fn load_cover_editor(
    scope: ForumAuth,
    topic_id: String,
    locale: String,
) -> Result<super::topic_cover::TopicCoverEditorState, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Outcome {
        forum_topic_cover_editor: super::topic_cover::TopicCoverEditorState,
    }
    let response: Outcome = request(
        Some(scope),
        "query ForumTopicCoverEditor($topicId: UUID!, $locale: String!) { forumTopicCoverEditor(topicId: $topicId, locale: $locale) { cover { mediaId coverUrl sourceRevision relationRevision } choices { id originalName } canChoose } }",
        serde_json::json!({ "topicId": topic_id, "locale": locale }),
    )
    .await?;
    Ok(response.forum_topic_cover_editor)
}

pub(super) async fn save_cover(
    scope: ForumAuth,
    topic_id: String,
    locale: String,
    snapshot: super::topic_cover::TopicCover,
    media_id: Option<String>,
) -> Result<super::topic_cover::TopicCover, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Outcome {
        set_forum_topic_cover: super::topic_cover::TopicCover,
    }
    let response: Outcome = request(
        Some(scope),
        "mutation SetForumTopicCover($topicId: UUID!, $locale: String!, $input: SetForumTopicCoverInput!) { setForumTopicCover(topicId: $topicId, locale: $locale, input: $input) { mediaId coverUrl sourceRevision relationRevision } }",
        serde_json::json!({
            "topicId": topic_id, "locale": locale, "input": {
                "mediaId": media_id,
                "expectedSourceRevision": snapshot.source_revision,
                "expectedRelationRevision": snapshot.relation_revision,
            }
        }),
    )
    .await?;
    Ok(response.set_forum_topic_cover)
}
