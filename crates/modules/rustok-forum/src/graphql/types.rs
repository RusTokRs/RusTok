use async_graphql::{InputObject, SimpleObject};
use rustok_api::{RichTextDocument, RichTextView};
use rustok_profiles_ports::GqlProfileSummary;
use serde_json::Value;
use uuid::Uuid;

use crate::graphql::connection::ListConnection;

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumCategory {
    pub id: Uuid,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub image_url: Option<String>,
    pub cover_url: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub topic_count: i32,
    pub reply_count: i32,
    pub moderated: bool,
    pub is_subscribed: bool,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumSavedQuoteReference {
    pub target_kind: String,
    pub target_id: Uuid,
    pub revision_id: String,
    pub locale: String,
}

impl From<crate::dto::ForumSavedQuoteReference> for GqlForumSavedQuoteReference {
    fn from(value: crate::dto::ForumSavedQuoteReference) -> Self {
        Self {
            target_kind: value.target_kind,
            target_id: value.target_id,
            revision_id: value.revision_id,
            locale: value.locale,
        }
    }
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumTopicTag {
    pub id: Uuid,
    pub name: String,
}

impl From<crate::dto::TopicTag> for GqlForumTopicTag {
    fn from(value: crate::dto::TopicTag) -> Self {
        Self {
            id: value.id,
            name: value.name,
        }
    }
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumTopic {
    pub id: Uuid,
    pub cover_url: Option<String>,
    pub quote_revision_id: Option<String>,
    pub saved_quotes: Vec<GqlForumSavedQuoteReference>,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub category_id: Uuid,
    pub author_id: Option<Uuid>,
    pub author_profile: Option<GqlProfileSummary>,
    pub title: String,
    pub slug: String,
    pub body: RichTextView,
    pub body_plain_text: String,
    pub metadata: Value,
    pub status: String,
    pub is_deleted: bool,
    pub tags: Vec<String>,
    pub tag_terms: Vec<GqlForumTopicTag>,
    pub channel_slugs: Vec<String>,
    pub vote_score: i32,
    pub current_user_vote: Option<i32>,
    pub is_subscribed: bool,
    pub solution_reply_id: Option<Uuid>,
    /// Exact topic-author affordance on the storefront audience read.
    pub can_manage_solution: bool,
    pub can_manage_cover: bool,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub reply_count: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumTopicListItem {
    pub id: Uuid,
    pub cover_url: Option<String>,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub category_id: Uuid,
    pub author_id: Option<Uuid>,
    pub author_profile: Option<GqlProfileSummary>,
    pub title: String,
    pub slug: String,
    pub metadata: Value,
    pub status: String,
    pub is_deleted: bool,
    pub tag_terms: Vec<GqlForumTopicTag>,
    pub channel_slugs: Vec<String>,
    pub vote_score: i32,
    pub current_user_vote: Option<i32>,
    pub is_subscribed: bool,
    pub solution_reply_id: Option<Uuid>,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub reply_count: i32,
    pub created_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumReply {
    pub id: Uuid,
    pub quote_revision_id: Option<String>,
    pub saved_quotes: Vec<GqlForumSavedQuoteReference>,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub topic_id: Uuid,
    pub author_id: Option<Uuid>,
    pub author_profile: Option<GqlProfileSummary>,
    pub content: RichTextView,
    pub content_plain_text: String,
    pub status: String,
    pub is_deleted: bool,
    pub vote_score: i32,
    pub current_user_vote: Option<i32>,
    pub is_solution: bool,
    pub parent_reply_id: Option<Uuid>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumUserStats {
    pub user_id: Uuid,
    pub topic_count: i32,
    pub reply_count: i32,
    pub solution_count: i32,
    pub updated_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumWidgetCatalog {
    pub catalog_version: String,
    pub builder_contract_version: String,
    pub consumer_min_version: String,
    pub compatibility_matrix: Vec<GqlForumWidgetCompatibilityEntry>,
    pub items: Vec<GqlForumWidgetCatalogItem>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumWidgetCompatibilityEntry {
    pub provider_contract_version: String,
    pub consumer_min_version: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumWidgetCatalogItem {
    pub widget_type: String,
    pub data_contract_version: String,
    pub props_schema: Value,
    pub capability_requirements: GqlForumWidgetCapabilityRequirements,
    pub fallback_mode: String,
    pub error_mapping: GqlForumWidgetErrorMapping,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumWidgetCapabilityRequirements {
    pub preview: bool,
    pub publish: bool,
    pub moderation_view: bool,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumWidgetErrorMapping {
    pub validation: String,
    pub sanitize: String,
    pub rbac: String,
    pub runtime: String,
}

#[derive(InputObject)]
pub struct CreateForumTopicInput {
    pub locale: String,
    pub category_id: Uuid,
    pub title: String,
    pub slug: Option<String>,
    pub body: RichTextDocument,
    pub metadata: Option<Value>,
    pub tags: Vec<String>,
    pub channel_slugs: Option<Vec<String>>,
}

#[derive(InputObject)]
pub struct UpdateForumTopicInput {
    pub locale: String,
    pub expected_source_revision_id: Option<String>,
    pub remove_quote_revision_ids: Option<Vec<String>>,
    pub title: Option<String>,
    pub body: Option<RichTextDocument>,
    pub metadata: Option<Value>,
    pub tags: Option<Vec<String>>,
    pub channel_slugs: Option<Vec<String>>,
}

#[derive(InputObject)]
pub struct CreateForumReplyInput {
    pub locale: String,
    pub content: RichTextDocument,
    pub parent_reply_id: Option<Uuid>,
}

#[derive(InputObject)]
pub struct CreateForumCategoryInput {
    pub locale: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: Option<i32>,
    pub moderated: bool,
    pub allows_topics: Option<bool>,
}

#[derive(InputObject)]
pub struct UpdateForumCategoryInput {
    pub locale: String,
    pub name: Option<String>,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub position: Option<i32>,
    pub moderated: Option<bool>,
    pub allows_topics: Option<bool>,
}

pub type ForumCategoryConnection = ListConnection<GqlForumCategory>;
