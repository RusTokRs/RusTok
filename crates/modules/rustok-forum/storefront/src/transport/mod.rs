mod auth_scope;
mod composer_graphql;
mod composer_native_server;
#[cfg(target_arch = "wasm32")]
pub(crate) mod cover_upload;
mod graphql_adapter;
mod native_server_adapter;
mod native_server_adapter_pages;
pub(crate) mod topic_cover;

#[cfg(feature = "ssr")]
pub use native_server_adapter::forum_reactions_enabled_for_tenant;

use crate::model::{
    CreateStorefrontForumReplyDraft, CreateStorefrontForumTopicDraft, ForumReplyPage,
    ForumTopicPage, StorefrontForumCategoryRouteResolution, StorefrontForumCreatedReply,
    StorefrontForumCreatedTopic, StorefrontForumData, StorefrontForumQuoteContent,
    StorefrontForumQuoteTargetKind, StorefrontForumTopicRouteResolution,
};
use serde::{Deserialize, Serialize};

pub type TransportError = graphql_adapter::ApiError;
pub(crate) use auth_scope::{ForumAudience, ForumAuth, scope_unavailable};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StorefrontForumBulkReadResult {
    pub processed: u64,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
    #[serde(rename = "snapshotAt")]
    pub snapshot_at: String,
}

fn use_native_transport() -> bool {
    cfg!(any(feature = "ssr", feature = "hydrate"))
}

/// Resolves the exact published historical quote through the selected storefront transport.
pub async fn fetch_storefront_quote_content(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, TransportError> {
    if use_native_transport() {
        native_server_adapter::fetch_storefront_quote_content_server(
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_quote_content_graphql(
            None,
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    }
}

pub(crate) async fn fetch_storefront_quote_content_scoped(
    scope: ForumAuth,
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, TransportError> {
    let audience = scope.audience()?;
    if use_native_transport() {
        native_server_adapter::fetch_storefront_quote_content_scoped_server(
            audience,
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_quote_content_graphql(
            Some(scope),
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    }
}

/// Owner-visible historical quote read for authors and moderators.
pub async fn fetch_storefront_quote_content_owner(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, TransportError> {
    if use_native_transport() {
        native_server_adapter::fetch_storefront_quote_content_owner_server(
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_quote_content_owner_graphql(
            target_kind,
            target_id,
            revision_id,
            locale,
        )
        .await
    }
}

pub async fn fetch_storefront_forum(
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
) -> Result<StorefrontForumData, TransportError> {
    if use_native_transport() {
        native_server_adapter::fetch_storefront_forum_server(
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_forum_graphql(
            None,
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
        )
        .await
    }
}

pub(crate) async fn fetch_storefront_forum_scoped(
    scope: ForumAuth,
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
) -> Result<StorefrontForumData, TransportError> {
    let audience = scope.audience()?;
    if use_native_transport() {
        native_server_adapter::fetch_storefront_forum_scoped_server(
            audience,
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_forum_graphql(
            Some(scope),
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
        )
        .await
    }
}

/// Fetches the next topic page for the list variant the surface is holding.
///
/// The cursor is opaque and variant-specific, so `read_state_available` is part of the page request:
/// both transports continue on the service that produced the cursor instead of re-pointing it.
/// A failed page never falls back to the other transport.
pub(crate) async fn fetch_storefront_forum_topic_page(
    scope: ForumAuth,
    selected_category_id: Option<String>,
    after: String,
    locale: Option<String>,
    read_state_available: bool,
    selection: crate::model::ForumTopicSelection,
) -> Result<ForumTopicPage, TransportError> {
    let audience = scope.audience()?;
    if use_native_transport() {
        native_server_adapter_pages::fetch_storefront_forum_topic_page_scoped_server(
            audience,
            selected_category_id,
            after,
            locale,
            read_state_available,
            selection,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_forum_topic_page_graphql(
            Some(scope),
            selected_category_id,
            after,
            locale,
            read_state_available,
            selection,
        )
        .await
    }
}

/// Fetches the next reply page of one topic through the selected transport.
pub(crate) async fn fetch_storefront_forum_reply_page(
    scope: ForumAuth,
    topic_id: String,
    after: String,
    locale: Option<String>,
) -> Result<ForumReplyPage, TransportError> {
    let audience = scope.audience()?;
    if use_native_transport() {
        native_server_adapter_pages::fetch_storefront_forum_reply_page_scoped_server(
            audience, topic_id, after, locale,
        )
        .await
    } else {
        graphql_adapter::fetch_storefront_forum_reply_page_graphql(
            Some(scope),
            topic_id,
            after,
            locale,
        )
        .await
    }
}

pub async fn fetch_storefront_topic_current_revision(
    topic_id: String,
    locale: Option<String>,
) -> Result<Option<String>, TransportError> {
    if use_native_transport() {
        native_server_adapter::fetch_storefront_topic_current_revision_server(topic_id, locale)
            .await
    } else {
        graphql_adapter::fetch_storefront_topic_current_revision_graphql(topic_id, locale).await
    }
}

pub async fn fetch_storefront_reply_current_revision(
    reply_id: String,
    locale: Option<String>,
) -> Result<Option<String>, TransportError> {
    if use_native_transport() {
        native_server_adapter::fetch_storefront_reply_current_revision_server(reply_id, locale)
            .await
    } else {
        graphql_adapter::fetch_storefront_reply_current_revision_graphql(reply_id, locale).await
    }
}

pub(crate) async fn change_storefront_topic_solution(
    scope: ForumAuth,
    topic_id: String,
    reply_id: String,
    clear: bool,
) -> Result<bool, TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        native_server_adapter::change_storefront_topic_solution_server(
            scope.audience()?,
            topic_id,
            reply_id,
            clear,
        )
        .await
    } else {
        graphql_adapter::change_storefront_topic_solution_graphql(scope, topic_id, reply_id, clear)
            .await
    }
}

pub(crate) async fn report_storefront_topic(
    scope: ForumAuth,
    topic_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        native_server_adapter::report_storefront_topic_server(topic_id, reason_code, locale).await
    } else {
        graphql_adapter::report_storefront_topic_graphql(Some(scope), topic_id, reason_code, locale)
            .await
    }
}

pub(crate) async fn report_storefront_reply(
    scope: ForumAuth,
    reply_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        native_server_adapter::report_storefront_reply_server(reply_id, reason_code, locale).await
    } else {
        graphql_adapter::report_storefront_reply_graphql(Some(scope), reply_id, reason_code, locale)
            .await
    }
}

pub async fn resolve_storefront_category_route(
    locale: String,
    slug: String,
) -> Result<Option<StorefrontForumCategoryRouteResolution>, TransportError> {
    if use_native_transport() {
        native_server_adapter::resolve_storefront_category_route_server(locale, slug).await
    } else {
        graphql_adapter::resolve_storefront_category_route_graphql(locale, slug).await
    }
}

pub async fn resolve_storefront_topic_route(
    locale: String,
    short_id: String,
    slug: String,
) -> Result<Option<StorefrontForumTopicRouteResolution>, TransportError> {
    if use_native_transport() {
        native_server_adapter::resolve_storefront_topic_route_server(locale, short_id, slug).await
    } else {
        graphql_adapter::resolve_storefront_topic_route_graphql(locale, short_id, slug).await
    }
}

/// Creates a topic through the single selected storefront transport.
///
/// The native `#[server]` path and the GraphQL path carry the same owner command
/// contract; a failed selected transport never falls back to the other path.
pub(crate) async fn create_storefront_forum_topic(
    scope: ForumAuth,
    draft: CreateStorefrontForumTopicDraft,
) -> Result<StorefrontForumCreatedTopic, TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        composer_native_server::create_storefront_topic_server(draft).await
    } else {
        composer_graphql::create_storefront_topic_graphql(Some(scope), draft).await
    }
}

pub(crate) async fn create_storefront_forum_reply(
    scope: ForumAuth,
    draft: CreateStorefrontForumReplyDraft,
) -> Result<StorefrontForumCreatedReply, TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        composer_native_server::create_storefront_reply_server(draft).await
    } else {
        composer_graphql::create_storefront_reply_graphql(Some(scope), draft).await
    }
}

pub async fn mark_storefront_topic_read(
    topic_id: String,
    locale: Option<String>,
) -> Result<(), TransportError> {
    if use_native_transport() {
        native_server_adapter::mark_storefront_topic_read_server(topic_id, locale).await
    } else {
        graphql_adapter::mark_storefront_topic_read_graphql(None, topic_id, locale).await
    }
}

pub(crate) async fn mark_storefront_topic_read_scoped(
    scope: ForumAuth,
    topic_id: String,
    locale: Option<String>,
) -> Result<(), TransportError> {
    scope.require_write()?;
    if use_native_transport() {
        native_server_adapter::mark_storefront_topic_read_server(topic_id, locale).await
    } else {
        graphql_adapter::mark_storefront_topic_read_graphql(Some(scope), topic_id, locale).await
    }
}

pub async fn mark_storefront_category_read(
    category_id: String,
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<StorefrontForumBulkReadResult, TransportError> {
    if use_native_transport() {
        native_server_adapter::mark_storefront_category_read_server(
            category_id,
            cursor,
            limit,
            locale,
        )
        .await
    } else {
        graphql_adapter::mark_storefront_category_read_graphql(category_id, cursor, limit, locale)
            .await
    }
}

pub async fn mark_all_storefront_topics_read(
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<StorefrontForumBulkReadResult, TransportError> {
    if use_native_transport() {
        native_server_adapter::mark_all_storefront_topics_read_server(cursor, limit, locale).await
    } else {
        graphql_adapter::mark_all_storefront_topics_read_graphql(cursor, limit, locale).await
    }
}
