//! The Fly inspector reads these Blog owner projections only during native SSR.

use super::{native_context, public_blog_error, requested_locale, security_context};
use crate::model::{BlogCategoryOption, BlogPublishedArticleOption, BlogTagOption};
use leptos::prelude::ServerFnError;

/// Bounded authoring suggestions. Use the logged-in Blog reader's own scope;
/// a request for the editor never needs private text or a preview token.
pub async fn load_page_builder_published_articles(
    locale: String,
    title: Option<String>,
) -> Result<Vec<BlogPublishedArticleOption>, ServerFnError> {
    use rustok_blog::{BlogPostStatus, PostListQuery, PostSortField, PostSortOrder};

    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::BLOG_POSTS_READ,
        )
    {
        return Err(ServerFnError::new("Blog article options are unavailable"));
    }
    let locale = requested_locale(Some(locale), context.tenant.default_locale.as_str());
    let result = context
        .post_service()
        .list_posts_with_locale_fallback(
            context.tenant.id,
            security_context(&context.auth),
            PostListQuery {
                status: Some(BlogPostStatus::Published),
                locale: Some(locale),
                title,
                per_page: Some(24),
                sort_by: Some(PostSortField::PublishedAt),
                sort_order: Some(PostSortOrder::Desc),
                ..Default::default()
            },
            Some(context.tenant.default_locale.as_str()),
        )
        .await
        .map_err(public_blog_error)?;
    Ok(result
        .items
        .into_iter()
        .filter(|post| post.status == BlogPostStatus::Published && post.published_at.is_some())
        .map(|post| BlogPublishedArticleOption {
            slug: post.slug,
            title: post.title,
        })
        .collect())
}

/// Read the bounded owner projection; the editor does not need category settings.
pub async fn load_page_builder_category_options(
    locale: String,
) -> Result<Vec<BlogCategoryOption>, ServerFnError> {
    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::BLOG_CATEGORIES_READ,
        )
    {
        return Err(ServerFnError::new("Blog category options are unavailable"));
    }
    let locale = requested_locale(Some(locale), context.tenant.default_locale.as_str());
    context
        .category_service()
        .public_directory(context.tenant.id, &locale, false)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| BlogCategoryOption {
                    id: row.id.to_string(),
                    name: row.name,
                })
                .collect()
        })
        .map_err(public_blog_error)
}

/// The editor can read tags only with the same request-effective list permission as Blog.
pub async fn load_page_builder_tag_options(
    locale: String,
) -> Result<Vec<BlogTagOption>, ServerFnError> {
    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::TAGS_LIST,
        )
    {
        return Err(ServerFnError::new("Blog tag options are unavailable"));
    }
    let fallback = context.tenant.default_locale.as_str();
    let locale = requested_locale(Some(locale), fallback);
    context
        .tag_service()
        .editorial_tag_options(
            context.tenant.id,
            security_context(&context.auth),
            &locale,
            fallback,
        )
        .await
        .map(|items| {
            items
                .into_iter()
                .map(|item| BlogTagOption {
                    slug: item.slug,
                    name: item.name,
                })
                .collect()
        })
        .map_err(public_blog_error)
}
