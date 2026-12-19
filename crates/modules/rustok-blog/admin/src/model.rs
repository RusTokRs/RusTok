use rustok_api::{Patch, RichTextDocument, RichTextView};
use serde::{Deserialize, Serialize};
pub(crate) mod widget;
pub use widget::{
    BlogWidgetIssue, BlogWidgetPreviewRequest, BlogWidgetPropertyRequest, BlogWidgetPropertySchema,
    BlogWidgetValidation, BlogWidgetValidationRequest,
};

/// Sort column of the admin post list, spelled as the Blog GraphQL enum.
///
/// The admin list is keyset-paged, so the sort is part of the transport request and
/// the cursor is bound to it: changing either value restarts the list at page one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlogPostSortField {
    PublishedAt,
    UpdatedAt,
    #[default]
    CreatedAt,
}

impl BlogPostSortField {
    /// The GraphQL enum value. Kept next to the serde attribute so the wire spelling
    /// has one owner; `blog_post_admin_sort_tokens_match_the_wire_spelling` asserts the
    /// two agree.
    pub fn as_graphql(self) -> &'static str {
        match self {
            Self::PublishedAt => "PUBLISHED_AT",
            Self::UpdatedAt => "UPDATED_AT",
            Self::CreatedAt => "CREATED_AT",
        }
    }

    pub fn from_graphql(value: &str) -> Option<Self> {
        match value {
            "PUBLISHED_AT" => Some(Self::PublishedAt),
            "UPDATED_AT" => Some(Self::UpdatedAt),
            "CREATED_AT" => Some(Self::CreatedAt),
            _ => None,
        }
    }
}

/// Sort direction of the admin post list, spelled as the Blog GraphQL enum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlogPostSortOrder {
    Asc,
    #[default]
    Desc,
}

impl BlogPostSortOrder {
    /// The GraphQL enum value; see [`BlogPostSortField::as_graphql`].
    pub fn as_graphql(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }

    pub fn from_graphql(value: &str) -> Option<Self> {
        match value {
            "ASC" => Some(Self::Asc),
            "DESC" => Some(Self::Desc),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogPostList {
    pub items: Vec<BlogPostListItem>,
    /// Present only when another page exists.
    #[serde(rename = "nextCursor", default)]
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlogPostListItem {
    pub id: String,
    pub title: String,
    #[serde(rename = "effectiveLocale")]
    pub effective_locale: String,
    pub slug: Option<String>,
    pub excerpt: Option<String>,
    pub status: String,
    #[serde(rename = "authorId", default)]
    pub author_id: Option<String>,
    /// Display-name projection of the GraphQL author profile enrichment.
    /// Absent on the native transport, which has no profile runtime data.
    #[serde(rename = "authorProfile", default)]
    pub author_profile: Option<BlogAuthorProfileName>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "publishedAt")]
    pub published_at: Option<String>,
    #[serde(rename = "scheduledAt")]
    pub scheduled_at: Option<String>,
    #[serde(rename = "isPinned", default)]
    pub is_pinned: bool,
    #[serde(rename = "pinnedAt")]
    pub pinned_at: Option<String>,
}

/// The single field the admin list needs from the owner's author-profile
/// enrichment: the localized display name shown in the Author column.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlogAuthorProfileName {
    #[serde(rename = "displayName")]
    pub display_name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogPostDetail {
    pub id: String,
    #[serde(rename = "requestedLocale")]
    pub requested_locale: String,
    #[serde(rename = "effectiveLocale")]
    pub effective_locale: String,
    #[serde(rename = "availableLocales")]
    pub available_locales: Vec<String>,
    pub title: String,
    pub slug: Option<String>,
    pub excerpt: Option<String>,
    pub content: Option<RichTextView>,
    #[serde(rename = "contentPlainText")]
    pub content_plain_text: Option<String>,
    pub status: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    #[serde(rename = "publishedAt")]
    pub published_at: Option<String>,
    #[serde(rename = "scheduledAt")]
    pub scheduled_at: Option<String>,
    #[serde(rename = "isPinned", default)]
    pub is_pinned: bool,
    #[serde(rename = "pinnedAt")]
    pub pinned_at: Option<String>,
    pub tags: Vec<String>,
    #[serde(rename = "categoryId")]
    pub category_id: Option<String>,
    #[serde(rename = "channelSlugs", default)]
    pub channel_slugs: Vec<String>,
    #[serde(rename = "featuredImageUrl")]
    pub featured_image_url: Option<String>,
    #[serde(rename = "seoTitle")]
    pub seo_title: Option<String>,
    #[serde(rename = "seoDescription")]
    pub seo_description: Option<String>,
    pub version: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlogCategoryOption {
    pub id: String,
    pub name: String,
}

/// Full admin projection of a Blog category. Categories are Taxonomy-owned
/// canonically; Blog owns membership, settings and the admin command surface.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogCategoryDetail {
    pub id: String,
    pub locale: String,
    #[serde(rename = "effectiveLocale")]
    pub effective_locale: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    pub position: i32,
    /// RFC 3339 timestamp.
    #[serde(rename = "createdAt")]
    pub created_at: String,
    /// RFC 3339 timestamp; absent when the list projection has no update stamp.
    #[serde(rename = "updatedAt")]
    pub updated_at: Option<String>,
}

/// Create payload for the category admin form. `parent_id` selects the
/// Taxonomy parent (None is the tree root); `position` is the canonical
/// sibling position the owner clamps to the sibling count.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogCategoryDraft {
    pub locale: String,
    pub name: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    pub position: Option<i32>,
}

/// Update payload. `Patch` keeps "field not supplied" distinct from "clear the
/// field" for the description, mirroring the owner's MaybeUndefined contract.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogCategoryUpdate {
    pub locale: String,
    pub name: Option<String>,
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub description: Patch<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BlogModerationCommentList {
    pub items: Vec<BlogModerationComment>,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlogModerationComment {
    pub id: String,
    pub revision: String,
    #[serde(rename = "effectiveLocale")]
    pub effective_locale: String,
    #[serde(rename = "authorId")]
    pub author_id: Option<String>,
    #[serde(rename = "contentPreview")]
    pub content_preview: String,
    pub status: String,
    #[serde(rename = "parentCommentId")]
    pub parent_comment_id: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlogModerationStatus {
    Approved,
    Spam,
    Trash,
}

/// Only owner-confirmed outcomes are represented here. Transport errors remain errors.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlogModerationOutcome {
    Applied,
    Rejected,
    StaleRevision,
}

impl BlogModerationStatus {
    pub const fn graphql_value(self) -> &'static str {
        match self {
            Self::Approved => "APPROVED",
            Self::Spam => "SPAM",
            Self::Trash => "TRASH",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BlogPostDraft {
    pub command_id: uuid::Uuid,
    pub locale: String,
    pub version: Option<i32>,
    pub title: String,
    pub slug: String,
    pub excerpt: String,
    pub content: RichTextDocument,
    pub publish: bool,
    pub tags: Vec<String>,
    /// None is the uncategorized state; an explicit UUID selects a Blog-owned category.
    pub category_id: Option<String>,
    /// An empty list means publication to all channels (owner contract).
    pub channel_slugs: Vec<String>,
    pub featured_image_url: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    /// RFC 3339 timestamp; absent means unscheduled.
    pub scheduled_at: Option<String>,
    /// The form may change schedule only while the post is a draft.
    pub schedule_editable: bool,
}

/// Rejection is returned only from a durable failed creation receipt. Transport
/// errors leave the logical command unresolved, including authorization loss.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum BlogPostCreationOutcome {
    Created(String),
    Rejected(String),
}

/// A prepared edit, distinct from a creation draft. Omitted fields preserve owner
/// state; nullable fields retain the canonical Keep / Set / Clear contract.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlogPostUpdate {
    pub command_id: uuid::Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<RichTextDocument>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub excerpt: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub category_id: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_slugs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub featured_image_url: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub seo_title: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub seo_description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub scheduled_at: Patch<String>,
    pub version: i32,
}

/// A minted draft preview token. The plaintext `token` exists only in the mint
/// result — the backend stores a SHA-256 digest — so the admin surface shows it
/// exactly once, next to the storefront preview path that carries it as a URL
/// fragment.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlogPreviewToken {
    pub id: String,
    pub token: String,
    #[serde(rename = "postId")]
    pub post_id: String,
    /// RFC 3339 timestamp.
    #[serde(rename = "expiresAt")]
    pub expires_at: String,
    /// RFC 3339 timestamp.
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

/// A minimal published article choice for the Page Builder host.
#[cfg(feature = "ssr")]
pub struct BlogPublishedArticleOption {
    pub slug: String,
    pub title: String,
}

/// A minimal, routable tag choice for the Page Builder host.
#[cfg(feature = "ssr")]
pub struct BlogTagOption {
    pub slug: String,
    pub name: String,
}
