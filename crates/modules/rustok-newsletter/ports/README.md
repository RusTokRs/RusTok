# rustok-newsletter-ports

Newsletter owns the `newsletter.campaign` contract. This package exposes the
campaign trait and content-provider contract without loading the owner runtime
or a database driver in the default build. It is not an installable module.

A consumer accepts a `NewsletterCampaignPort` supplied by its host. An embedded
host or trusted module can enable `embedded` to resolve the registered factory
via `embedded::campaign_port_from_host`; this feature uses the platform host
context, not the Newsletter implementation. The host constructs trusted
tenant-bound `PortContext` values with grants and a remaining deadline. Writes
also require an idempotency key. See the [owner API](../CRATE_API.md) for behavior
and the [registry](../contracts/newsletter-fba-registry.json) for evidence.

A separate workspace that consumes this package from the repository needs
the same Fluent path patches as the RusToK workspace, because the shared
API's locale types use the vendored Fluent crates.
