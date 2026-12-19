#[cfg(feature = "ssr")]
pub async fn fetch_category_directory(
    locale: &str,
    root_only: bool,
    published_only: bool,
) -> Result<Vec<rustok_blog::BlogCategoryDirectoryEntry>, leptos::prelude::ServerFnError> {
    native_server_adapter::read_category_directory(locale, root_only, published_only).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn fetch_tag_directory(
    locale: &str,
) -> Result<Vec<rustok_blog::BlogTagDirectoryEntry>, leptos::prelude::ServerFnError> {
    native_server_adapter::read_tag_directory(locale).await
}

#[cfg(feature = "ssr")]
pub(crate) async fn fetch_editorial_feed(
    locale: &str,
    featured_selection: rustok_blog::PublicFeaturedSelection<'_>,
    latest_selection: rustok_blog::PublicLatestSelection<'_>,
) -> Result<crate::core::editorial::EditorialPage, leptos::prelude::ServerFnError> {
    native_server_adapter::read_editorial_feed(locale, featured_selection, latest_selection).await
}

#[cfg(feature = "ssr")]
pub mod feed;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub mod graphql_adapter;
pub mod native_server_adapter;

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
use crate::core::BlogStorefrontFetchRequest;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
use crate::model::BlogPostDetail;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
use crate::model::StorefrontBlogData;
#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
use crate::model::{BlogCommentCreateRequest, BlogCommentDetail};
use leptos::prelude::ServerFnError;
use rustok_ui_transport::UiTransportError;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
use rustok_ui_transport::UiTransportPath;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
use rustok_ui_transport::execute_selected_transport;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(error) => write!(f, "{error}"),
            Self::ServerFn(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(value: ServerFnError) -> Self {
        Self::ServerFn(value.to_string())
    }
}

pub type BlogTransportError = UiTransportError;

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        UiTransportPath::NativeServer
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

#[cfg(feature = "ssr")]
fn configured_fallback_tenant_slug(requested: Option<&str>) -> Result<String, ServerFnError> {
    let configured = configured_tenant_slug().ok_or_else(|| {
        ServerFnError::new("Blog storefront server function requires a configured tenant fallback")
    })?;
    let requested = requested.map(str::trim).filter(|value| !value.is_empty());
    if let Some(requested) = requested
        && requested != configured
    {
        return Err(ServerFnError::new(
            "Blog storefront tenant fallback does not match the configured host tenant",
        ));
    }
    Ok(configured)
}

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub(crate) fn configured_tenant_slug() -> Option<String> {
    [
        "RUSTOK_TENANT_SLUG",
        "NEXT_PUBLIC_TENANT_SLUG",
        "NEXT_PUBLIC_DEFAULT_TENANT_SLUG",
    ]
    .into_iter()
    .find_map(|key| {
        std::env::var(key).ok().and_then(|value| {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
    })
}

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub async fn fetch_blog(
    request: BlogStorefrontFetchRequest,
    comments_page: u64,
) -> Result<StorefrontBlogData, BlogTransportError> {
    let native_request = request.clone();
    execute_selected_transport(
        "blog",
        selected_transport_path(),
        move || native_server_adapter::fetch_blog(native_request, comments_page),
        move || graphql_adapter::fetch_blog(request, comments_page),
    )
    .await
}

#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
pub async fn create_comment(
    token: Option<String>,
    request: BlogCommentCreateRequest,
) -> Result<BlogCommentDetail, BlogTransportError> {
    #[cfg(all(feature = "comment-island", not(feature = "ssr")))]
    {
        let _ = token;
        return native_server_adapter::create_comment(request)
            .await
            .map_err(|error| UiTransportError::native("blog_comment_create", error));
    }
    #[cfg(any(feature = "ssr", not(feature = "comment-island")))]
    {
        let native_request = request.clone();
        execute_selected_transport(
            "blog_comment_create",
            selected_transport_path(),
            move || native_server_adapter::create_comment(native_request),
            move || graphql_adapter::create_comment(token, request),
        )
        .await
    }
}

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub async fn fetch_post_by_preview_token(
    token: String,
    locale: Option<String>,
) -> Result<Option<BlogPostDetail>, BlogTransportError> {
    let native_token = token.clone();
    let native_locale = locale.clone();
    execute_selected_transport(
        "blog_preview_post",
        selected_transport_path(),
        move || native_server_adapter::fetch_post_by_preview_token(native_token, native_locale),
        move || graphql_adapter::fetch_post_by_preview_token(token, locale),
    )
    .await
}

/// Compose owner feed and Search IO behind the module transport boundary.
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlogPageData {
    pub data: StorefrontBlogData,
    pub search_total: Option<u64>,
    pub search_page: usize,
    pub recent_posts: Option<Result<Vec<crate::model::BlogPostListItem>, String>>,
    pub related_posts: Vec<crate::model::BlogPostListItem>,
}

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
async fn read_article_listing(
    feed: &BlogStorefrontFetchRequest,
    category_id: Option<String>,
) -> Result<Vec<crate::model::BlogPostListItem>, String> {
    let listing = BlogStorefrontFetchRequest {
        post_slug: String::new(),
        locale: feed.locale.clone(),
        tag: None,
        category_id,
        posts_after: None,
    };
    fetch_blog(listing, 1)
        .await
        .map(|result| result.posts.items)
        .map_err(|error| error.to_string())
}

#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub async fn fetch_blog_page(
    request: crate::core::BlogPageRequest,
    layout: crate::core::BlogLayout,
) -> Result<BlogPageData, String> {
    let mut feed = request.feed.clone();
    if !layout.is_article() {
        feed.post_slug.clear();
    }
    let mut data = fetch_blog(feed, request.comments_page)
        .await
        .map_err(|error| error.to_string())?;
    let selected = data.selected_post.as_ref();
    let selected_id = selected.map(|post| post.id.as_str());
    let has_sidebar = layout.listing_sidebar()
        || (layout == crate::core::BlogLayout::Sidebar && selected.is_some());
    let filtered_listing = request.feed.tag.is_some()
        || request.feed.category_id.is_some()
        || request.feed.posts_after.is_some();

    let mut related_posts = Vec::new();
    if let Some(post) = selected
        && let Some(category) = post.category_id.as_ref()
    {
        match read_article_listing(&request.feed, Some(category.clone())).await {
            Ok(items) => crate::core::add_related_posts(
                post,
                &mut related_posts,
                items
                    .into_iter()
                    .take(4)
                    .filter(|candidate| candidate.category_id.as_ref() == Some(category)),
            ),
            Err(error) => tracing::warn!(%error, "Blog related category listing is unavailable"),
        }
    }
    let needs_related_fallback = selected.is_some() && related_posts.len() < 3;
    let global_listing = if has_sidebar || needs_related_fallback {
        Some(if filtered_listing {
            read_article_listing(&request.feed, None).await
        } else {
            Ok(data.posts.items.clone())
        })
    } else {
        None
    };
    if needs_related_fallback && let Some(post) = selected {
        match global_listing.as_ref() {
            Some(Ok(items)) => crate::core::add_related_posts(
                post,
                &mut related_posts,
                items.iter().take(5).cloned(),
            ),
            Some(Err(error)) => {
                tracing::warn!(%error, "Blog related fallback listing is unavailable")
            }
            None => {}
        }
    }
    let recent_posts = if has_sidebar {
        global_listing.map(|result| {
            result.map(|items| {
                items
                    .into_iter()
                    .filter(|post| Some(post.id.as_str()) != selected_id)
                    .take(4)
                    .collect()
            })
        })
    } else {
        None
    };
    let Some(query) = request.query else {
        return Ok(BlogPageData {
            data,
            search_total: None,
            search_page: request.search_page,
            recent_posts,
            related_posts,
        });
    };
    let filters = crate::core::blog_search_filters(&request.feed);
    let result = rustok_search_storefront::transport::fetch_search_page(
        query,
        request.feed.locale,
        None,
        filters,
        request.feed.tag,
        crate::core::BLOG_SEARCH_PAGE_SIZE,
        (request.search_page - 1) * crate::core::BLOG_SEARCH_PAGE_SIZE,
    )
    .await
    .map_err(|error| error.to_string())?;
    let total = result.total;
    data.posts = crate::core::map_blog_search_results(result)?;
    Ok(BlogPageData {
        data,
        search_total: Some(total),
        search_page: request.search_page,
        recent_posts,
        related_posts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_test_profile_uses_graphql_transport_without_native_fallback() {
        #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
        #[cfg(any(feature = "ssr", feature = "hydrate"))]
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);
    }
}
