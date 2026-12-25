# rustok-newsletter-ports

Newsletter owns the `newsletter.campaign` contract. This package exposes the
campaign trait and content-provider contract without loading the owner runtime
or a database driver in any feature profile. It is not an installable module.

A consumer accepts a `NewsletterCampaignPort` supplied by its host. An embedded
host or trusted module depends on `rustok-newsletter-embedded` to resolve the
registered factory via `rustok_newsletter_embedded::campaign_port_from_host`.
The native support package uses the platform host context, not the Newsletter
implementation. The host constructs trusted
tenant-bound `PortContext` values with grants and a remaining deadline. Writes
also require an idempotency key. See the [owner API](../CRATE_API.md) for behavior
and the [registry](../contracts/newsletter-fba-registry.json) for evidence.

### Contributing content from a native module

In your module's `register_runtime_extensions` hook, use the separate native support package
and call:

```rust,ignore
use rustok_newsletter_ports::ContentSourceSlug;
use rustok_newsletter_embedded::NewsletterContentSources;

let slug = ContentSourceSlug::new("classifieds")
    .map_err(|error| rustok_core::Error::Internal(error.to_string()))?;
NewsletterContentSources::register(extensions, slug, make_classifieds_provider)
```

The factory receives `&rustok_api::HostRuntimeContext` and returns
`Option<Arc<dyn NewsletterContentProvider>>`. Return `None` if your provider's
runtime dependencies are unavailable. Depend on the ports and embedded support packages, not on the
Newsletter implementation; the host collects this contribution automatically.
The host derives the owning module from the registration hook. Two contributions
cannot claim the same slug. Newsletter verifies the owner is enabled for the
campaign tenant before invoking the factory. The provider must scope its read
to the request tenant and return only publication-eligible content, using the
registered slug, distinct non-nil item identities, canonical effective locale
(including fallback), and respecting the item limit. `ContentSourceSlug` uses
the same validation for construction and deserialization; the preview checks
`ContentFetchRequest::validate_response` before processing any returned items.
A source can return a validated
`NewsletterStorefrontRoute` even without a configured public URL. Consumers
must select a storefront and resolve its route before using it as a link.
For storefronts that serve canonical module routes, construct
`NewsletterStorefrontBase::new("https://store.example/fr")` from trusted
configuration and pass it to `fetch_campaign_content`. For example,
`/modules/blog?slug=release` resolves to
`https://store.example/fr/modules/blog?slug=release`. Do not pass a request
host or the admin URL. Pass `None` for a preview without storefront links.
Custom route layouts still own their mapping.

A separate workspace that consumes this package from the repository needs
the same Fluent path patches as the RusToK workspace, because the shared
API's locale types use the vendored Fluent crates.

## Verify an independent source

Run `cargo test --locked -p rustok-newsletter-embedded --test native_source`.
The test is a separate Rust crate that registers a Classifieds source through
`RusToKModule`, retrieves it by its source slug, and reads a localized item.
It links the platform registration contract, but not the Newsletter
implementation. The Newsletter owner's tests separately exercise tenant
enablement, permissions, and campaign reads. Neither test deploys a module
or sends mail.
