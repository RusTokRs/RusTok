# Documentation `rustok-content`

`rustok-content` is the shared content/orchestration module of the platform. It no longer
owns product CRUD for blog/forum/pages, but holds the common rich-text, locale and
conversion contracts that domain modules rely on.

For the active richtext boundary, neutral wire types live in
`rustok-api::richtext`; this module owns executable profiles, validation,
normalization, safe HTML rendering, and plain-text extraction in the portable
`rustok-content-richtext` package. Domain modules
retain their locale rows and body storage. The obsolete core richtext/format
implementation and generic shared-node service have been removed under the
[central plan](../../../../docs/modules/rich-text-implementation-plan.md).

## Purpose

- publish a shared content/orchestration runtime contract;
- reuse platform locale selection and own rich-text validation and conversion semantics;
- provide domain modules with a stable orchestration layer without reverting to shared product storage.

## Scope

- `ContentOrchestrationService`, orchestration audit/idempotency and canonical URL state;
- shared richtext policy and the platform locale re-exports without shared domain-body
  persistence;
- opt-in same-origin delivery of the canonical browser frame artifacts selected
  from `packages/richtext/dist/asset-manifest.json` at build time;
- conversion flows `topic <-> post`, split/merge topic and canonical URL policy, including prohibition of cross-target canonical collisions and alias shadowing;
- owner-owned GraphQL query `resolveCanonicalRoute` for canonical URL read contract;
- historical Content-node counts through `load_post_stats_snapshot` and `ContentCountSnapshot`;
- orchestration tables, audit trail and domain events;
- absence of product-owned CRUD/runtime adapters for blog/forum/pages.

## Integration

- Blog, Forum and Comments use the portable policy and API locale helpers;
  the existing Blog/Forum host composition retains Content for cross-owner
  orchestration. Pages retains its own Content runtime dependency;
- `rustok-content-orchestration` holds the integration bridge and GraphQL mutations conversion path;
- `apps/server` assembles GraphQL roots; the dashboard reads post counts from Blog;
- `rustok-index` depends on canonical URL and reindex semantics, but does not become the owner of orchestration logic;
- RBAC, idempotency and unsafe-input validation must remain part of the module-level contract.

## Verification

- `npm run verify:content:orchestration` — compile-free guardrail for orchestration RBAC/idempotency/audit/outbox/canonical URL invariants, targeted collision rollback/no-outbox evidence markers and docs/registry synchronization.
- `cargo xtask module validate content`
- `cargo xtask module test content`
- targeted tests for orchestration commands, canonical URL collision/alias shadowing rollback, locale fallback and rich-text validation

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Content Runbook](./runbook.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)
- [Richtext implementation plan](../../../../docs/modules/rich-text-implementation-plan.md)
