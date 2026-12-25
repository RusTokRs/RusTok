# rustok-content

## Purpose

`rustok-content` provides shared content helpers and a port-based cross-domain orchestration core for RusToK.

The target richtext boundary keeps neutral document/read-projection types in
`rustok-api::richtext` and executable profiles, validation, safe HTML rendering,
and plain-text extraction in the Content-owned `rustok-content-richtext`
support package (re-exported by the Content runtime). Blog, Forum, Comments,
and future consumers continue to own their localized rows and revisions. See
the [central implementation plan](../../../docs/modules/rich-text-implementation-plan.md).

## Responsibilities

- Provide `ContentModule` metadata for the runtime registry.
- Own shared content entities, shared migrations, and orchestration state.
- Provide shared slug helpers and the executable richtext policy. The Content
  locale facade re-exports the platform selection helpers from `rustok-api`.
- Provide the first executable richtext policy: `article`, `discussion`, and
  `comment` profiles; strict tree/attribute/link validation; deterministic
  normalization; one escaped semantic HTML renderer; and one plain-text
  projection.
- The compatibility `richtext-assets` feature re-exports the shared browser
  editor router owned by `rustok-web`. Embedded UI hosts enable that delivery
  feature directly, without selecting the Content domain runtime.
- Own orchestration state, idempotency, audit records, and canonical URL/alias mappings for cross-domain flows.
- Retain `ContentCountSnapshot` and `load_post_stats_snapshot` for historical
  Content-node counts. Live dashboard post counts are owned by Blog.
- Expose a port-based `ContentOrchestrationService` that delegates domain work through `ContentOrchestrationBridge`.
- Publish only orchestration-facing RBAC for `forum_topics:*` and `blog_posts:*`.

## Interactions

- Depends on `rustok-core` for permissions, events, and `SecurityContext`.
- Depends on `rustok-api` for shared tenant/auth/request and GraphQL helper contracts.
- Exposes only its shared canonical-route GraphQL query; product CRUD GraphQL,
  REST, admin, and storefront entry points remain domain-owned.
- Blog, Forum and Comments use the portable policy package and
  `rustok-api::locale` directly, not this owner runtime. Pages retains its
  separate Content status/storage dependency.
- Declares permissions via `rustok-core::Permission`.
- `ContentOrchestrationService` enforces orchestration permissions from
  `AuthContext.permissions`, persists idempotency/audit state, and publishes
  orchestration events. Runtime adapters for domain conversions live outside the
  shared helper layer and implement `ContentOrchestrationBridge`.
  Promotion passes the caller's effective `SecurityContext` to the bridge so
  the destination owner can authorize creation of new tags.
- `rustok-content-orchestration` owns the runtime bridge implementation and its
  live GraphQL mutations for `topic ↔ post`, `split_topic`, and `merge_topics`.
- `apps/server` only composes the owner-provided GraphQL roots and dashboard
  post analytics helper.

- Canonical routes are derived from owner identity and are never stored.
  Redirects live in the owner tables: `blog_post_routes` (Blog, keyed by
  `(tenant_id, source_route)` because Blog slugs are global) and
  `forum_topic_routes` (Forum, keyed by `(tenant_id, locale, source_route)`).
  Blog and Forum publish `CanonicalUrlChanged` and `UrlAliasPurged` through the
  Events writer in the transaction that changes their routes.
- `rustok-content` publishes the read port `CanonicalRouteResolver` in
  `rustok-content-ports`.
  `rustok-content-orchestration` implements it over the owner tables.
  Consumers (SEO, storefront, GraphQL) receive the port as
  `SharedCanonicalRouteResolver`; `rustok-content` does not write owner tables.
  `BlogPostRouteOwner::release_slug_route_in_tx` lets Blog claim a slug that a
  retired redirect still holds, and `remove_post_routes_in_tx` purges a deleted
  post's routes.

Richtext policy is the production runtime gate for Blog, Forum, and Comments.
Their owner services select fixed profiles and keep locale in owner rows. The
obsolete core richtext/format helpers, generic `NodeService`, generic category
CRUD/runtime entities, and unused generic content entity DataLoaders are removed
from the public runtime surface. Retained historical category migrations remain
only for database compatibility; Blog/Forum and other domain modules own their
live category aggregates and hierarchy rules. Pages accepts only its
owner-selected Page Builder document format. Blog/Comments initial schemas are
canonical and their corrective migration/conversion artifacts are absent.

## Entry points

- `ContentModule`
- `ContentOrchestrationService`
- `ContentOrchestrationBridge`
- `load_post_stats_snapshot`
- `ContentCountSnapshot`
- `graphql::ContentQuery` (feature `graphql`)
- owner-neutral content DTO/entity helpers documented by `CRATE_API.md`
- `richtext::{RichTextProfile, validate_and_normalize, render_html, plain_text}`
- `richtext_assets::router` (feature `richtext-assets`)

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

