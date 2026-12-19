use crate::comments_pagination::{COMMENTS_PAGE_SIZE, bounded_comments_request_page};
use crate::core::BlogStorefrontFetchRequest;
#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
use crate::model::{BlogCommentCreateRequest, BlogCommentDetail};
use crate::model::{BlogPostDetail, BlogPostList, StorefrontBlogData};
#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
use rustok_api::RichTextDocument;
use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use super::{ApiError, configured_tenant_slug};

const STOREFRONT_BLOG_QUERY: &str = "query StorefrontBlog($postSlug: String!, $filter: PublicPostsFilter, $locale: String, $commentsPage: Int!, $commentsPerPage: Int!, $includePost: Boolean!) { selectedPost: postBySlug(slug: $postSlug, locale: $locale) @include(if: $includePost) { id version effectiveLocale title slug excerpt categoryId categoryName authorProfile { userId handle displayName tags avatarMediaId } content { document html } contentPlainText status publishedAt tags featuredImageUrl publicComments(locale: $locale, page: $commentsPage, perPage: $commentsPerPage) { availability cachedSnapshot total items { id effectiveLocale authorId contentPreview parentCommentId createdAt } } } posts: publicBlogPosts(filter: $filter) { nextCursor items { id title effectiveLocale slug excerpt categoryId categoryName status publishedAt tags featuredImageUrl authorProfile { userId handle displayName tags avatarMediaId } } } }";
#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
const CREATE_BLOG_COMMENT_MUTATION: &str = "mutation CreateBlogComment($postId: UUID!, $input: CreateBlogCommentInput!) { createBlogComment(postId: $postId, input: $input) { id requestedLocale effectiveLocale postId authorId content { document html } contentPlainText status parentCommentId createdAt updatedAt } }";
const POST_BY_PREVIEW_TOKEN_QUERY: &str = "query PostByPreviewToken($token: String!, $locale: String) { postByPreviewToken(token: $token, locale: $locale) { id version effectiveLocale title slug excerpt categoryId categoryName authorProfile { userId handle displayName tags avatarMediaId } content { document html } contentPlainText status publishedAt tags featuredImageUrl } }";

#[derive(Debug, Deserialize)]
struct StorefrontBlogResponse {
    #[serde(rename = "selectedPost")]
    selected_post: Option<BlogPostDetail>,
    posts: BlogPostList,
}

#[derive(Debug, Serialize)]
struct StorefrontBlogVariables {
    #[serde(rename = "postSlug")]
    post_slug: String,
    #[serde(rename = "includePost")]
    include_post: bool,
    filter: PublicPostsFilter,
    locale: Option<String>,
    #[serde(rename = "commentsPage")]
    comments_page: u64,
    #[serde(rename = "commentsPerPage")]
    comments_per_page: u64,
}

#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
#[derive(Debug, Deserialize)]
struct CreateBlogCommentResponse {
    #[serde(rename = "createBlogComment")]
    create_blog_comment: BlogCommentDetail,
}

#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
#[derive(Debug, Serialize)]
struct CreateBlogCommentVariables {
    #[serde(rename = "postId")]
    post_id: String,
    input: CreateBlogCommentInput,
}

#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
#[derive(Debug, Serialize)]
struct CreateBlogCommentInput {
    #[serde(rename = "commandId")]
    command_id: String,
    locale: String,
    content: RichTextDocument,
    #[serde(rename = "parentCommentId")]
    parent_comment_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct PublicPostsFilter {
    #[serde(skip_serializing_if = "Option::is_none", rename = "categoryId")]
    category_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    locale: Option<String>,
    #[serde(rename = "perPage")]
    per_page: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<String>,
}

async fn request<V, T>(query: &str, variables: V, token: Option<String>) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        token,
        configured_tenant_slug(),
        None,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn fetch_blog(
    fetch_request: BlogStorefrontFetchRequest,
    comments_page: u64,
) -> Result<StorefrontBlogData, ApiError> {
    let response: StorefrontBlogResponse = request(
        STOREFRONT_BLOG_QUERY,
        StorefrontBlogVariables {
            include_post: !fetch_request.post_slug.trim().is_empty(),
            post_slug: fetch_request.post_slug,
            filter: PublicPostsFilter {
                category_id: fetch_request.category_id,
                tag: fetch_request.tag,
                locale: fetch_request.locale.clone(),
                per_page: 6,
                after: fetch_request.posts_after,
            },
            locale: fetch_request.locale,
            comments_page: bounded_comments_request_page(comments_page),
            comments_per_page: COMMENTS_PAGE_SIZE,
        },
        None,
    )
    .await?;

    Ok(StorefrontBlogData {
        selected_post: response.selected_post,
        posts: response.posts,
    })
}

#[cfg(any(feature = "comment-island", not(feature = "ssr")))]
pub async fn create_comment(
    token: Option<String>,
    request_data: BlogCommentCreateRequest,
) -> Result<BlogCommentDetail, ApiError> {
    let response: CreateBlogCommentResponse = request(
        CREATE_BLOG_COMMENT_MUTATION,
        CreateBlogCommentVariables {
            post_id: request_data.post_id,
            input: CreateBlogCommentInput {
                command_id: request_data.command_id,
                locale: request_data.locale,
                content: request_data.content,
                parent_comment_id: request_data.parent_comment_id,
            },
        },
        token,
    )
    .await?;

    Ok(response.create_blog_comment)
}

#[derive(Debug, Deserialize)]
struct PostByPreviewTokenResponse {
    #[serde(rename = "postByPreviewToken")]
    post_by_preview_token: Option<BlogPostDetail>,
}

#[derive(Debug, Serialize)]
struct PostByPreviewTokenVariables {
    token: String,
    locale: Option<String>,
}

pub async fn fetch_post_by_preview_token(
    token: String,
    locale: Option<String>,
) -> Result<Option<BlogPostDetail>, ApiError> {
    let response: PostByPreviewTokenResponse = request(
        POST_BY_PREVIEW_TOKEN_QUERY,
        PostByPreviewTokenVariables { token, locale },
        None,
    )
    .await?;

    Ok(response.post_by_preview_token)
}
