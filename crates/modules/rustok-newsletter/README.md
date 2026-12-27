# rustok-newsletter

Newsletter subscriber management, campaign lifecycle, and email delivery orchestration for the RusToK platform.

## Purpose

This module provides a cross-domain newsletter system that aggregates content from
multiple source modules (blog, forum, commerce) and delivers email campaigns to
subscriber lists.

## Architecture

### Bounded Context

Newsletter is a standalone bounded context, not a sub-feature of any source module:

- **Subscriber management** — subscription state, confirmation and suppression; confirmation tokens are checked, but delivery is not yet wired
- **Campaign lifecycle** — draft → scheduled → sending → sent / cancelled
- **Content aggregation** — source modules implement `NewsletterContentProvider`
- **Delivery** — not wired; future delivery goes through `rustok-email-ports`, not the Email implementation

### Cross-Module Integration

The [ports package](ports/README.md) exposes `NewsletterCampaignPort` and
`NewsletterContentProvider`. The subscriber adapter remains in the owner crate. Resolve the embedded campaign port with
`rustok_newsletter_embedded::campaign_port_from_host` after the host applies module extensions. The port
requires the effective module-policy reader and trusted tenant-bound user
grants. Native sources register through their standard module hook, without server changes or a connector. See the
[provider registration guide](ports/README.md#contributing-content-from-a-native-module) and
[campaign registry](contracts/newsletter-fba-registry.json).

The platform supplies a [storage binding](docs/README.md#storage-binding)
to each admitted operation. Newsletter services and entities use it for
data isolation across campaign and subscriber operations.

## Module Layout

```
src/
  lib.rs              crate facade, re-exports
  module.rs           RusToKModule, MigrationSource, runtime registration
  error.rs            domain error contract
  domain/             state machines, value objects, invariants
  dto/                request/response data contracts
  entities/           SeaORM entity mappings
  services/           application use cases
  ports/              cross-boundary port implementations
  migrations/         schema migrations
  graphql/            GraphQL adapters
```

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)

## License

Workspace license applies.

