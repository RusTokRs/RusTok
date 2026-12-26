# Blog

Blog publishes localized articles for a tenant and its storefront channels.
Editors create, preview, schedule and publish posts. Readers browse published
articles and can participate in discussions when Comments is available.

## Purpose and responsibilities

Blog owns the article lifecycle, routes, translations, channel visibility,
category membership and tag attachments. Start with the
[developer guide](docs/README.md) to trace a change from a client to storage.

## Entry points

| To… | Start here |
| --- | --- |
| Understand storage, ownership and host composition | [Architecture](docs/architecture.md) |
| Create a draft, schedule publication or diagnose a missing article | [Publishing](docs/publishing.md) |
| Integrate a Rust client, REST handler or GraphQL consumer | [Public API](CRATE_API.md) · [Rust ports](ports/README.md) |
| Change categories, comments, widgets or a client | [Feature guides](docs/README.md#features-and-clients) |
| Run a first test or review release evidence | [Testing](docs/testing.md) · [Implementation plan](docs/implementation-plan.md) |
| Publish due posts, expire tokens or repair counts | [Operator commands](cli/README.md) |

## Interactions

Taxonomy owns shared vocabulary and category hierarchy. Blog asks
`rustok-channel` for active Channel identities and enforces article visibility.
Comments owns threads and moderation. An unavailable Comments provider leaves
the article readable. [Ownership and integrations](docs/architecture.md)

## Known Limitations / Pending Implementation

- The public composer supports creation. Editorial bulk actions commit per post.
  The Leptos retired-route replacement still needs host preflight for a permanent HTTP redirect.
- Browser storage loss can interrupt command recovery. Preview reads have no
  audit trail. Mounted client recovery, count reconciliation and standalone
  deployment still require [acceptance evidence](docs/implementation-plan.md#remaining-acceptance-gates).
- The post list supports localized title filtering. Full-text/faceted discovery
  belongs to platform Search. See [feature boundaries](docs/publishing.md#feature-boundaries).
