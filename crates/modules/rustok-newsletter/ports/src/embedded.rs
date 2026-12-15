//! Typed discovery and content contributions for embedded Newsletter.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use rustok_api::HostRuntimeContext;

use rustok_core::{Error, ModuleRuntimeExtensions};

use crate::{ContentSourceSlug, NewsletterCampaignPort, NewsletterContentProvider};

/// The Newsletter owner publishes its factory during module registration.
#[derive(Clone, Copy)]
pub struct NewsletterCampaignFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn NewsletterCampaignPort>>,
);

/// Resolve the selected provider without linking the Newsletter runtime.
pub fn campaign_port_from_host(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn NewsletterCampaignPort>> {
    let factory = host.shared_get::<NewsletterCampaignFactory>()?;
    (factory.0)(host)
}

/// Builds a source module's provider from the standard embedded host context.
pub type NewsletterContentFactory =
    fn(&HostRuntimeContext) -> Option<Arc<dyn NewsletterContentProvider>>;

/// A provider declaration and its owner identity, as recorded at registration.
#[derive(Clone, Copy)]
pub struct NewsletterContentSource {
    owner: &'static str,
    factory: NewsletterContentFactory,
}

impl NewsletterContentSource {
    pub fn owner(&self) -> &'static str {
        self.owner
    }

    pub fn build(&self, host: &HostRuntimeContext) -> Option<Arc<dyn NewsletterContentProvider>> {
        (self.factory)(host)
    }
}

/// Host-collected native contributions. The default package does not depend
/// on the module registry; this bridge exists only in embedded builds.
#[derive(Clone, Default)]
pub struct NewsletterContentSources(Arc<HashMap<ContentSourceSlug, NewsletterContentSource>>);

impl NewsletterContentSources {
    /// Publish a named source inside a native module's registration hook.
    /// The owner is derived from the hook, and a slug must have one owner.
    pub fn register(
        extensions: &mut ModuleRuntimeExtensions,
        slug: ContentSourceSlug,
        factory: NewsletterContentFactory,
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            Error::Internal("Newsletter content source requires module registration".into())
        })?;
        // Revalidate at the boundary: a slug can also come from deserialization.
        let slug = ContentSourceSlug::new(slug.as_str()).map_err(|error| {
            Error::Internal(format!(
                "invalid Newsletter content source for {owner}: {error}"
            ))
        })?;
        let sources = extensions.get_or_insert_with(Self::default);
        match Arc::make_mut(&mut sources.0).entry(slug) {
            Entry::Vacant(entry) => {
                entry.insert(NewsletterContentSource { owner, factory });
                Ok(())
            }
            Entry::Occupied(entry) => Err(Error::Internal(format!(
                "Newsletter content source `{}` already registered by `{}`",
                entry.key(),
                entry.get().owner
            ))),
        }
    }

    pub fn get(&self, slug: &ContentSourceSlug) -> Option<NewsletterContentSource> {
        self.0.get(slug).copied()
    }
}
