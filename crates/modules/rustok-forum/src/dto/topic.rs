use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use rustok_api::{RichTextDocument, RichTextView};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{ForumQuoteReferenceInput, ForumSavedQuoteReference};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::TopicStatus;

fn empty_topic_metadata() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateTopicInput {
    pub locale: String,
    pub category_id: Uuid,
    pub title: String,
    pub slug: Option<String>,
    pub body: RichTextDocument,
    #[serde(default = "empty_topic_metadata")]
    pub metadata: Value,
    pub tags: Vec<String>,
    pub channel_slugs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateTopicCommandInput {
    pub locale: String,
    pub category_id: Uuid,
    pub title: String,
    pub slug: Option<String>,
    pub body: RichTextDocument,
    #[serde(default = "empty_topic_metadata")]
    pub metadata: Value,
    pub tags: Vec<String>,
    pub channel_slugs: Option<Vec<String>>,
    #[serde(default)]
    pub quotes: Vec<ForumQuoteReferenceInput>,
}

impl CreateTopicCommandInput {
    pub fn into_parts(self) -> (CreateTopicInput, Vec<ForumQuoteReferenceInput>) {
        (
            CreateTopicInput {
                locale: self.locale,
                category_id: self.category_id,
                title: self.title,
                slug: self.slug,
                body: self.body,
                metadata: self.metadata,
                tags: self.tags,
                channel_slugs: self.channel_slugs,
            },
            self.quotes,
        )
    }
}

impl From<CreateTopicInput> for CreateTopicCommandInput {
    fn from(input: CreateTopicInput) -> Self {
        Self {
            locale: input.locale,
            category_id: input.category_id,
            title: input.title,
            slug: input.slug,
            body: input.body,
            metadata: input.metadata,
            tags: input.tags,
            channel_slugs: input.channel_slugs,
            quotes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct UpdateTopicInput {
    pub locale: String,
    pub title: Option<String>,
    pub body: Option<RichTextDocument>,
    pub metadata: Option<Value>,
    pub tags: Option<Vec<String>>,
    pub channel_slugs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct UpdateTopicCommandInput {
    pub locale: String,
    pub title: Option<String>,
    pub body: Option<RichTextDocument>,
    pub metadata: Option<Value>,
    pub tags: Option<Vec<String>>,
    pub channel_slugs: Option<Vec<String>>,
    pub quotes: Option<Vec<ForumQuoteReferenceInput>>,
    /// Decimal ID of the localized source revision read by the editor; "0" asserts
    /// that the requested locale has no revision. Omission makes no client assertion.
    pub expected_source_revision_id: Option<String>,
    /// Remove only these existing target revision IDs from the asserted source revision.
    /// Mutually exclusive with `quotes`; requires a positive source revision assertion.
    pub remove_quote_revision_ids: Option<Vec<String>>,
}

impl UpdateTopicCommandInput {
    pub fn into_parts(self) -> (UpdateTopicInput, Option<Vec<ForumQuoteReferenceInput>>) {
        (
            UpdateTopicInput {
                locale: self.locale,
                title: self.title,
                body: self.body,
                metadata: self.metadata,
                tags: self.tags,
                channel_slugs: self.channel_slugs,
            },
            self.quotes,
        )
    }
}

impl From<UpdateTopicInput> for UpdateTopicCommandInput {
    fn from(input: UpdateTopicInput) -> Self {
        Self {
            locale: input.locale,
            title: input.title,
            body: input.body,
            metadata: input.metadata,
            tags: input.tags,
            channel_slugs: input.channel_slugs,
            quotes: None,
            expected_source_revision_id: None,
            remove_quote_revision_ids: None,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    async_graphql::Enum,
)]
#[serde(rename_all = "snake_case")]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum ForumTopicListOrder {
    #[default]
    Latest,
    Top,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, IntoParams)]
pub struct ListTopicsFilter {
    pub search: Option<String>,
    #[serde(default)]
    pub order: ForumTopicListOrder,
    #[serde(default)]
    pub solved_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub status: Option<TopicStatus>,
    pub locale: Option<String>,
    /// Opaque cursor returned as `next_cursor` by the previous page.
    pub after: Option<String>,
    #[serde(
        default = "default_per_page",
        deserialize_with = "crate::dto::deserialize_forum_read_limit"
    )]
    pub per_page: u64,
}

impl Default for ListTopicsFilter {
    fn default() -> Self {
        Self {
            search: None,
            order: ForumTopicListOrder::Latest,
            solved_only: false,
            tag_id: None,
            category_id: None,
            status: None,
            locale: None,
            after: None,
            per_page: default_per_page(),
        }
    }
}

impl ListTopicsFilter {
    pub(crate) fn normalize_selection(&mut self) -> ForumResult<()> {
        if self.tag_id.is_some_and(|id| id.is_nil()) {
            return Err(ForumError::Validation(
                "Forum topic tag ID must not be nil".into(),
            ));
        }
        let raw = self.search.as_deref().unwrap_or("").trim();
        if raw.is_empty() {
            self.search = None;
            return Ok(());
        }
        let search = raw.to_lowercase();
        if search.chars().count() > 200 {
            return Err(ForumError::Validation(
                "Forum topic search exceeds 200 characters".into(),
            ));
        }
        // Turkish İ lowercases to two codepoints (i + dot); counting after
        // lowercasing guarantees we enforce the normalized budget, not the raw
        // input length. Storing lowercased search lets `matches_selection`
        // and SQL ILIKE use the same canonical form without per-row work.
        self.search = Some(search);
        Ok(())
    }

    pub(crate) fn matches_selection(&self, topic: &TopicListItem) -> bool {
        (!self.solved_only || topic.solution_reply_id.is_some())
            && self.search.as_deref().is_none_or(|search| {
                topic.title.to_lowercase().contains(search)
                    || topic.slug.to_lowercase().contains(search)
            })
    }

    /// Locale/channel arguments are already normalized by their canonical owner helpers.
    pub(crate) fn cursor_scope(
        &self,
        storage: rustok_api::StorageScope,
        viewer_id: Option<Uuid>,
        locale: &str,
        fallback: Option<&str>,
        channel: Option<&str>,
        storefront: bool,
    ) -> ForumResult<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let mut context = serde_json::to_vec(&(
            storage.for_adapter(),
            viewer_id,
            self.category_id,
            self.status,
            locale,
            fallback,
            channel,
            storefront,
            &self.search,
            self.order,
            self.solved_only,
        ))
        .map_err(|error| ForumError::Validation(error.to_string()))?;
        // Preserve the established scope for an unfiltered feed; an exact tag is a
        // new dimension, not a cursor authorization or a different visibility path.
        if let Some(tag_id) = self.tag_id {
            context.extend_from_slice(tag_id.as_bytes());
        }
        Ok(Sha256::digest(context).into())
    }
}

/// Opaque ranking position. Bound list cursors cannot cross a selection/context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicListCursor {
    pub is_pinned: bool,
    pub last_reply_at: Option<DateTime<FixedOffset>>,
    pub updated_at: DateTime<FixedOffset>,
    pub id: Uuid,
    pub reply_count: i32,
    pub order: ForumTopicListOrder,
    pub selection_scope: Option<[u8; 32]>,
}

impl TopicListCursor {
    pub fn encode(&self) -> String {
        // These concrete scalar fields are infallible JSON values.
        URL_SAFE_NO_PAD.encode(serde_json::json!(self).to_string())
    }

    pub fn decode(value: &str) -> ForumResult<Self> {
        let invalid = || ForumError::Validation("Forum topic list cursor is invalid".to_string());
        if value.len() > 4096 {
            return Err(invalid());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(value.trim())
            .map_err(|_| invalid())?;
        let cursor: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if cursor.reply_count < 0 {
            return Err(invalid());
        }
        Ok(cursor)
    }
}

/// One keyset page of topics. `next_cursor` is present only when another page exists;
/// the list never counts rows.
#[derive(Debug, Clone)]
pub struct TopicPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// REST body of the topic list: one page of list items plus the cursor for the next.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicListItemPage {
    pub items: Vec<TopicListItem>,
    pub next_cursor: Option<String>,
}

fn default_per_page() -> u64 {
    crate::dto::DEFAULT_FORUM_READ_LIMIT
}

/// A localized label for a tag attached to this topic. The taxonomy UUID, not the label, is its identity.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicTag {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicResponse {
    pub id: Uuid,
    /// Exact relation revision from the same database snapshot as the localized body.
    /// Decimal string preserves the full identifier on JavaScript transports.
    /// This is not publication proof or an authorization grant.
    pub quote_revision_id: Option<String>,
    /// Authored links belonging only to the displayed localized revision.
    #[serde(default)]
    pub saved_quotes: Vec<ForumSavedQuoteReference>,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub category_id: Uuid,
    pub author_id: Option<Uuid>,
    pub title: String,
    pub slug: String,
    pub body: RichTextView,
    pub body_plain_text: String,
    pub metadata: Value,
    pub status: String,
    pub is_deleted: bool,
    pub tags: Vec<String>,
    #[serde(default)]
    pub tag_terms: Vec<TopicTag>,
    pub channel_slugs: Vec<String>,
    pub vote_score: i32,
    pub current_user_vote: Option<i32>,
    pub is_subscribed: bool,
    pub solution_reply_id: Option<Uuid>,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub reply_count: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicListItem {
    pub id: Uuid,
    pub requested_locale: String,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub category_id: Uuid,
    pub author_id: Option<Uuid>,
    pub title: String,
    pub slug: String,
    pub metadata: Value,
    pub status: String,
    pub is_deleted: bool,
    /// A bounded preview; the detailed topic remains the complete tag projection.
    #[serde(default)]
    pub tag_terms: Vec<TopicTag>,
    pub channel_slugs: Vec<String>,
    pub vote_score: i32,
    pub current_user_vote: Option<i32>,
    pub is_subscribed: bool,
    pub solution_reply_id: Option<Uuid>,
    pub is_pinned: bool,
    pub is_locked: bool,
    pub reply_count: i32,
    pub created_at: String,
    /// Keyset sort key of this row, set by the owner listing. Never serialized.
    #[serde(skip)]
    pub(crate) sort_key: Option<TopicListCursor>,
}

#[cfg(test)]
mod tests {
    use super::{ListTopicsFilter, TopicResponse, UpdateTopicCommandInput};
    use crate::state_machine::TopicStatus;
    use rustok_api::{RichTextDocument, RichTextView};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn list_selection_wire_contract_has_one_default_and_typed_order() {
        use super::ForumTopicListOrder;
        let default: ListTopicsFilter = serde_json::from_value(json!({})).unwrap();
        assert_eq!(default.order, ForumTopicListOrder::Latest);
        assert!(!default.solved_only);
        let selected: ListTopicsFilter = serde_json::from_value(json!({
            "search": "topic", "order": "top", "solved_only": true,
        }))
        .unwrap();
        assert_eq!(selected.order, ForumTopicListOrder::Top);
        assert!(selected.solved_only);
        assert!(serde_json::from_value::<ListTopicsFilter>(json!({"order": "popular"})).is_err());
    }

    #[test]
    fn topic_selection_normalizes_unicode_and_validates_before_scanning() {
        let mut filter = ListTopicsFilter {
            search: Some("  ЁЖ  ".into()),
            ..Default::default()
        };
        filter.normalize_selection().expect("normalize");
        assert_eq!(filter.search.as_deref(), Some("ёж"));
        filter.normalize_selection().expect("idempotent");
        filter.search = Some(" \n ".into());
        filter.normalize_selection().expect("empty search");
        assert!(filter.search.is_none());
        for value in ["x".repeat(201), "İ".repeat(200)] {
            filter.search = Some(value);
            assert!(filter.normalize_selection().is_err());
        }
    }

    #[test]
    fn topic_cursor_roundtrips_rank_and_context_and_rejects_stale_or_malformed_tokens() {
        use super::{ForumTopicListOrder, TopicListCursor};
        let cursor = TopicListCursor {
            is_pinned: true,
            last_reply_at: Some(
                chrono::DateTime::parse_from_rfc3339("2026-10-17T12:30:00.123456789+02:00")
                    .unwrap(),
            ),
            updated_at: chrono::DateTime::parse_from_rfc3339("2026-10-17T11:30:00Z").unwrap(),
            id: Uuid::new_v4(),
            reply_count: 42,
            order: ForumTopicListOrder::Top,
            selection_scope: Some([23; 32]),
        };
        assert_eq!(TopicListCursor::decode(&cursor.encode()).unwrap(), cursor);
        let unbound = TopicListCursor {
            selection_scope: None,
            order: ForumTopicListOrder::Latest,
            ..cursor
        };
        assert_eq!(TopicListCursor::decode(&unbound.encode()).unwrap(), unbound);
        for token in [
            "not a cursor".into(),
            "x".repeat(4097),
            "djF8MHwtfDIwMjYtMTAtMTdUMDA6MDA6MDBafGlk".into(),
        ] {
            assert!(TopicListCursor::decode(&token).is_err());
        }
        assert!(
            TopicListCursor::decode(
                &TopicListCursor {
                    reply_count: -1,
                    ..cursor
                }
                .encode()
            )
            .is_err()
        );
    }

    #[test]
    fn selection_scope_binds_context_but_not_page_size_or_after() {
        let storage = rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap();
        let viewer = Some(Uuid::new_v4());
        let mut filter = ListTopicsFilter::default();
        let scope = filter
            .cursor_scope(storage, viewer, "en", Some("ru"), Some("web"), true)
            .unwrap();
        filter.per_page = 1;
        filter.after = Some("position".into());
        assert_eq!(
            scope,
            filter
                .cursor_scope(storage, viewer, "en", Some("ru"), Some("web"), true)
                .unwrap()
        );
        for changed in [
            filter.cursor_scope(
                rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
                viewer,
                "en",
                Some("ru"),
                Some("web"),
                true,
            ),
            filter.cursor_scope(storage, None, "en", Some("ru"), Some("web"), true),
            filter.cursor_scope(storage, viewer, "fr", Some("ru"), Some("web"), true),
            filter.cursor_scope(storage, viewer, "en", Some("fr"), Some("web"), true),
            filter.cursor_scope(storage, viewer, "en", Some("ru"), Some("mobile"), true),
            filter.cursor_scope(storage, viewer, "en", Some("ru"), Some("web"), false),
        ] {
            assert_ne!(scope, changed.unwrap());
        }
    }

    fn sample(body: &str) -> TopicResponse {
        let document = RichTextDocument::single_paragraph(body);
        TopicResponse {
            id: Uuid::new_v4(),
            quote_revision_id: None,
            saved_quotes: Vec::new(),
            requested_locale: "en".into(),
            locale: "en".into(),
            effective_locale: "en".into(),
            available_locales: vec!["en".into()],
            category_id: Uuid::new_v4(),
            author_id: None,
            title: "title".into(),
            slug: "slug".into(),
            body: RichTextView {
                document,
                html: format!("<p class=\"richtext-paragraph\">{body}</p>"),
            },
            body_plain_text: body.to_string(),
            metadata: json!({}),
            status: "open".into(),
            is_deleted: false,
            tags: vec![],
            tag_terms: vec![],
            channel_slugs: vec![],
            vote_score: 0,
            current_user_vote: None,
            is_subscribed: false,
            solution_reply_id: None,
            is_pinned: false,
            is_locked: false,
            reply_count: 0,
            created_at: "2024-01-01T00:00:00Z".into(),
            updated_at: "2024-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn list_topics_filter_uses_typed_status_wire_value() {
        let filter: ListTopicsFilter =
            serde_json::from_value(json!({"status": "closed"})).expect("deserialize status");
        assert_eq!(filter.status, Some(TopicStatus::Closed));
        assert_eq!(
            serde_json::to_value(&filter).expect("serialize filter")["status"],
            "closed"
        );
    }

    #[test]
    fn list_topics_filter_caps_external_page_size() {
        let filter: ListTopicsFilter =
            serde_json::from_value(json!({"per_page": 50_000})).expect("deserialize page size");
        assert_eq!(filter.per_page, crate::dto::MAX_FORUM_READ_LIMIT);
    }

    #[test]
    fn update_command_distinguishes_omitted_quotes_from_explicit_clear() {
        let omitted: UpdateTopicCommandInput = serde_json::from_value(json!({"locale": "en"}))
            .expect("omitted quotes should deserialize");
        assert!(omitted.quotes.is_none());

        let clear: UpdateTopicCommandInput =
            serde_json::from_value(json!({"locale": "en", "quotes": []}))
                .expect("explicit clear should deserialize");
        assert_eq!(clear.quotes, Some(Vec::new()));
    }

    #[test]
    fn topic_response_serde_uses_one_richtext_view() {
        let r = sample("plain");
        let v = serde_json::to_value(&r).expect("serialize");
        assert_eq!(v["body"]["document"]["type"], "doc");
        assert_eq!(
            v["body"]["html"],
            "<p class=\"richtext-paragraph\">plain</p>"
        );
        assert!(v.get("body_format").is_none());
        assert!(v.get("content_json").is_none());
        let d: TopicResponse = serde_json::from_value(v).expect("deserialize");
        assert_eq!(d.body.document, RichTextDocument::single_paragraph("plain"));
    }
}

#[cfg(test)]
mod flex_metadata_defaults {
    use super::*;
    #[test]
    fn absent_topic_metadata_defaults_to_an_object_and_explicit_null_is_distinct() {
        let input = CreateTopicInput {
            locale: "en".into(),
            category_id: Uuid::new_v4(),
            title: "Topic".into(),
            slug: None,
            body: RichTextDocument::single_paragraph("Body"),
            metadata: serde_json::json!({}),
            tags: vec![],
            channel_slugs: None,
        };
        let mut wire = serde_json::to_value(input).unwrap();
        wire.as_object_mut().unwrap().remove("metadata");
        assert_eq!(
            serde_json::from_value::<CreateTopicInput>(wire.clone())
                .unwrap()
                .metadata,
            serde_json::json!({})
        );
        assert_eq!(
            serde_json::from_value::<CreateTopicCommandInput>(wire.clone())
                .unwrap()
                .metadata,
            serde_json::json!({})
        );
        wire["metadata"] = Value::Null;
        assert_eq!(
            serde_json::from_value::<CreateTopicInput>(wire)
                .unwrap()
                .metadata,
            Value::Null
        );
    }
}
