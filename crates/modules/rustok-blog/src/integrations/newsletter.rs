//! Blog's read-only contribution to the public Newsletter contract.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::HostRuntimeContext;
use rustok_core::{ModuleRuntimeExtensions, events::TransactionalEventBus};
use rustok_newsletter_embedded::NewsletterContentSources;
use rustok_newsletter_ports::{
    ContentFetchRequest, ContentSourceSlug, NewsletterApiError, NewsletterContentItem,
    NewsletterContentProvider, NewsletterStorefrontRoute,
};
use uuid::Uuid;

use crate::services::{PostService, canonical_post_route};

const SOURCE: &str = "blog";

pub(crate) fn register(extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
    let slug = ContentSourceSlug::new(SOURCE)
        .map_err(|error| rustok_core::Error::Internal(error.to_string()))?;
    NewsletterContentSources::register(extensions, slug, build)
}

fn build(host: &HostRuntimeContext) -> Option<Arc<dyn NewsletterContentProvider>> {
    Some(Arc::new(BlogContentProvider {
        slug: ContentSourceSlug::new(SOURCE).ok()?,
        posts: PostService::new(host.db_clone(), TransactionalEventBus::read_only()),
    }))
}

struct BlogContentProvider {
    slug: ContentSourceSlug,
    posts: PostService,
}

#[async_trait]
impl NewsletterContentProvider for BlogContentProvider {
    fn source_slug(&self) -> ContentSourceSlug {
        self.slug.clone()
    }

    async fn fetch_content(
        &self,
        request: ContentFetchRequest,
    ) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
        if request.source_slug != self.slug || request.tenant_id.is_nil() {
            return Err(NewsletterApiError::ContentFetchFailed(
                "Blog requires its own source slug and a valid tenant".into(),
            ));
        }
        if request.limit == 0 {
            return Ok(vec![]);
        }
        let posts = self
            .posts
            .latest_global_public_posts(
                rustok_api::StorageScope::try_from(request.tenant_id).map_err(|_| {
                    NewsletterApiError::ContentFetchFailed("Invalid storage binding".into())
                })?,
                request.locale.as_deref(),
                request.since,
                request.limit,
            )
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Blog Newsletter content read failed");
                NewsletterApiError::ContentFetchFailed("Could not read public Blog posts".into())
            })?;
        posts
            .into_iter()
            .map(|post| {
                let published_at = post.published_at.ok_or_else(|| {
                    NewsletterApiError::ContentFetchFailed(
                        "Public Blog post is missing its publication time".into(),
                    )
                })?;
                Ok(NewsletterContentItem {
                    source_id: post.id,
                    source_slug: self.slug.clone(),
                    title: post.title,
                    summary: post.excerpt,
                    // A root-relative Blog route is not a canonical email link.
                    // This tenant-wide contract does not supply a recipient origin.
                    url: None,
                    storefront_route: Some(NewsletterStorefrontRoute::new(canonical_post_route(
                        &post.slug,
                    ))?),
                    image_url: post.featured_image_url.filter(|value| {
                        url::Url::parse(value).is_ok_and(|image| {
                            matches!(image.scheme(), "http" | "https") && image.has_host()
                        })
                    }),
                    published_at,
                    locale: post.effective_locale,
                    metadata: None,
                })
            })
            .collect()
    }

    async fn has_content(&self, tenant_id: Uuid) -> bool {
        self.fetch_content(ContentFetchRequest {
            tenant_id,
            source_slug: self.slug.clone(),
            locale: None,
            since: None,
            limit: 1,
        })
        .await
        .is_ok_and(|items| !items.is_empty())
    }
}
