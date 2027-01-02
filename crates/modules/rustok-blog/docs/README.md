# Blog developer guide

## Purpose

Blog owns editorial drafts, localized posts and publication workflows.

Start with [the publishing walkthrough](publishing.md) to follow one article
from draft to storefront. For a first code change, run the [REST edit and
replay test](testing.md#first-test). It uses the owner router and a local fixture.

## Responsibility Zone

Blog owns post state, revisions and publication admission; Taxonomy owns
canonical category identity and hierarchy. Search and Comments consume
owner facts through their published boundaries.

## Architecture and API

- [Architecture](architecture.md) — where to change a rule, how a request acquires its storage binding, which module owns each record.
- [Public Rust API](../CRATE_API.md) — supported operations, replay guarantees and public errors.
- [Published ports](../ports/README.md) — read an article from another component or prepare and save an editorial draft.
- [REST and GraphQL](publishing.md#calling-the-api) — find the schemas and use the correct entry point.

## Public SEO language context

Public post SEO by ID/slug consumes the host-provided exact Channel language
admission. The owner post response selects only existing translations in
the configured chain, filters alternate locale inventory and rechecks the
exact active Channel identity and published version. Independent editorial
translations are unchanged.

## Integration

### Features and clients

- [Publishing](publishing.md) — localized edits, preview credentials, scheduling, channel visibility and historical routes.
- [Category hierarchy](category-hierarchy-contract.md) — create, move and delete categories using the Taxonomy owner.
- [Comments and moderation](comments.md) — rendering during an outage, moderation retries and repairing counts.
- [Admin](../admin/README.md) and [storefront](../storefront/README.md) — Leptos integration, Page Builder widgets and article rendering. The corresponding Next.js packages are [Blog Admin](../../../../apps/next-admin/packages/blog) and [Blog storefront](../../../../apps/next-frontend/packages/rustok-blog).
- [CLI](../cli/README.md) — run maintenance, interpret partial results and resume a sweep.

## Verification

### Testing and delivery

- [Compare REST and GraphQL](testing.md#rest-and-graphql-comparison) — draft commands, accepted differences and the first shared scenario. See [pilot status](implementation-plan.md#rest-and-graphql-pilot).

- [Testing](testing.md) — package-scoped commands, database prerequisites and the boundary each test exercises.

## Related Documentation

- [Implementation plan](implementation-plan.md) — remaining acceptance gates, release readiness and evidence.
