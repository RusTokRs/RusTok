//! A source authored as a separate Rust test crate. No Newsletter runtime or
//! platform server is linked into this conformance test.
#![cfg(feature = "embedded")]

use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use async_trait::async_trait;
use rustok_api::HostRuntimeContext;
use rustok_core::{
    MigrationSource, MigrationTrait, ModuleRegistry, ModuleRuntimeExtensions, RusToKModule,
};
use rustok_newsletter_ports::{
    ContentFetchRequest, ContentSourceSlug, NewsletterApiError, NewsletterContentItem,
    NewsletterContentProvider, NewsletterStorefrontRoute, embedded::NewsletterContentSources,
};
use uuid::Uuid;

// Deliberately different identities: a public source key is not a module slug.
const SOURCE: &str = "classifieds-digest";
const OWNER: &str = "partner_classifieds";

fn source_slug() -> Result<ContentSourceSlug, NewsletterApiError> {
    ContentSourceSlug::new(SOURCE)
}

struct Classifieds;

impl MigrationSource for Classifieds {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![]
    }
}

impl RusToKModule for Classifieds {
    fn slug(&self) -> &'static str {
        OWNER
    }
    fn name(&self) -> &'static str {
        "Classifieds fixture"
    }
    fn description(&self) -> &'static str {
        "An independent newsletter source"
    }
    fn version(&self) -> &'static str {
        "0.0.0"
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        let source =
            source_slug().map_err(|error| rustok_core::Error::Internal(error.to_string()))?;
        NewsletterContentSources::register(extensions, source, |_| Some(Arc::new(Classifieds)))
    }
}

#[async_trait]
impl NewsletterContentProvider for Classifieds {
    fn source_slug(&self) -> ContentSourceSlug {
        source_slug().unwrap()
    }

    async fn fetch_content(
        &self,
        request: ContentFetchRequest,
    ) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
        if request.source_slug != source_slug()? || request.tenant_id.is_nil() || request.limit == 0
        {
            return Err(NewsletterApiError::ContentFetchFailed(
                "invalid classifieds request".into(),
            ));
        }
        let published_at = chrono::DateTime::UNIX_EPOCH;
        if request.since.is_some_and(|since| published_at <= since) {
            return Ok(vec![]);
        }
        let locale = if request.locale.as_deref() == Some("fr") {
            "fr"
        } else {
            "en"
        };
        Ok(vec![NewsletterContentItem {
            source_id: Uuid::from_u128(1),
            source_slug: request.source_slug,
            title: if locale == "fr" { "Chaises" } else { "Chairs" }.into(),
            summary: None,
            url: None,
            storefront_route: Some(NewsletterStorefrontRoute::new(
                "/modules/classifieds?slug=chairs",
            )?),
            image_url: None,
            published_at,
            locale: locale.into(),
            metadata: None,
        }])
    }

    async fn has_content(&self, tenant_id: Uuid) -> bool {
        !tenant_id.is_nil()
    }
}

#[test]
fn native_source_is_discoverable_without_the_newsletter_implementation() {
    let modules = ModuleRegistry::new().register(Classifieds);
    let extensions = modules.build_runtime_extensions().unwrap();
    let sources = extensions.get::<NewsletterContentSources>().unwrap();
    let slug = source_slug().unwrap();
    let source = sources.get(&slug).unwrap();
    assert_eq!(source.owner(), OWNER);
    assert_ne!(source.owner(), slug.as_str());

    let host = HostRuntimeContext::new(Default::default());
    let provider = source.build(&host).unwrap();
    assert_eq!(provider.source_slug(), slug);
    let result = provider.fetch_content(ContentFetchRequest {
        tenant_id: Uuid::from_u128(2),
        source_slug: slug,
        locale: Some("fr".into()),
        since: None,
        limit: 1,
    });
    // The in-memory fixture is immediately ready and needs no async runtime.
    let mut result = std::pin::pin!(result);
    let Poll::Ready(answer) = result
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("the in-memory source must not wait on infrastructure");
    };
    let items = answer.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Chaises");
    assert_eq!(items[0].locale, "fr");
    assert_eq!(
        items[0].storefront_route.as_ref().unwrap().as_str(),
        "/modules/classifieds?slug=chairs"
    );
}
