# Implementation plan for `rustok-content`

## Current state

`rustok-content` is the shared orchestration layer, not a product-storage
owner. Blog, forum, and pages retain their domain CRUD. This module owns the
richtext policy, canonical-route mapping, conversion orchestration, and
audit/idempotency state; shared locale selection belongs to `rustok-api`. The legacy Content counts are
not the dashboard post source; `apps/server` composes the Blog-owned reader.

The accepted architecture assigns executable richtext policy to this module,
and the first target policy is now implemented in the portable `richtext/` support package: the
`article`, `discussion`, and `comment` profiles validate the full initial
tree grammar, reject unknown structure/attributes, normalize Tiptap default
attributes and mark order, enforce raw/typed size limits, render escaped
semantic HTML, and extract plain text. The target boundary is recorded in
the [central Richtext plan](../../../../docs/modules/rich-text-implementation-plan.md):
neutral types live in `rustok-api::richtext`, while this module implements the
executable policy. Domain owners keep locale rows and persistence. Blog, Forum,
and Comments owner transports now use typed documents. Blog/Comments initial
schemas are canonical and their corrective migration/conversion artifacts are
deleted. The obsolete `rustok-core` richtext/format helpers, generic
format-bearing `NodeService`, unused entity DataLoaders, and Pages format input
have also been removed.

The portable dependency cutover removes the direct Content runtime imports
from Blog, Comments, and Forum. Their normal dependency graphs use
`rustok-content-richtext` and `rustok-api::locale`; the richtext package's own
normal graph contains no ORM, SQLx, or owner runtime. Existing Blog and Forum
host profiles still select Content for cross-owner orchestration, which is
outside the pure policy boundary. Comments now passes the strict FBA package
layout check; the remaining Blog Reactions edge and Forum owner bindings are
separate work. The architecture guard rejects reintroduction of these Content
runtime edges or non-policy dependencies in the portable package.
Local cutover evidence (2026-12-23): 700 passing scoped Rust unit tests
(Blog 241, Comments 36, Content 66, portable richtext 10, Forum 347;
one Blog test ignored), the selected server profile, five SSR packages,
and Blog CLI compile; browser schema/profile generation reproduces the exact
Rust exports. The Forum test fixtures now apply the actual Flex cache,
position-watermark, and versioned route-snapshot prerequisites. The richtext
policy implementations and fixtures are unchanged byte-for-byte. No external
provider deployment or full workspace test run is implied.

### Published canonical route read — pass 2 (2026-12-25)

The real selected `CanonicalRouteResolver`, its projected route DTO,
`SharedCanonicalRouteResolver` extension key and bounded normalization are
now published by co-located `rustok-content-ports`. The Content runtime
re-exports the same types for compatibility; Content orchestration remains
the sole production implementation over the existing Blog/Forum owner route
tables. SEO and native storefront SSR directly consume the portable package,
with no new resolver or owner-table bypass. The standalone SEO normal/build
tree no longer contains Content runtime; storefront's direct Content edge is
removed, while Pages and Pages storefront still bring Content transitively.

The portable response checks exact normalized matched URL, non-nil target,
bounded kind and locale, relative canonical path and redirect direction;
protocol-relative paths, browser-ambiguous backslashes and self-redirect loops fail closed. The same result
validation is applied by the owner and by the SEO, GraphQL and SSR consumers.
Native database/provider failures are typed unavailable errors, while
validation, permission and contract failures retain their appropriate classes.
SEO no longer classifies every canonical provider failure as a validation
error. Two refreshed CodeGraph structural passes resolved the canonical route trait
(10 references, two implementations) and its validation method (four production
callers and one test); source independently confirms the generic SEO/SSR
wrapper lookups. Three portable tests, all 45 content orchestration source checks and the
seven SEO hardening guards passed; Content strict FBA layout is green.
Three native resolver tests passed (exact input, owner-table unavailable without
fallback, and nonretryable authorization/invariant failure); actual SQLite
merge and Blog-to-Forum demotion alias/route regressions passed 2/2; the
SEO canonical-port error regression passed 1/1. The selected server
(`--no-default-features --features mod-seo`) and storefront SSR
(`--no-default-features --features ssr`) library checks passed. The SSR
check reports only two unrelated section-navigation dead-code warnings.
A fresh structural inventory now has 40 portable packages with 39 layout
passes; the separately maintained Workflow owner remains the sole layout
failure. Locked metadata has 94 portable and 24 runtime declaration pairs
from 12 owners.

The canonical URL guard already rejects cross-target canonical/alias conflicts
before state or outbox mutations; aliases are resolved before canonical routes.
The local README and runbook record the stable contract and incident recovery
procedure.

## Open results

1. **Prove reindex-drift recovery end to end.** Add targeted integration
   evidence for a corrected canonical route and the affected domain reindex,
   including partial-locale failure handling. Do not reintroduce shared-domain
   CRUD or a server-owned content SQL path.
   **Depends on:** typed reindex entry points in `rustok-index` and the owning
   domain module.
   **Done when:** the recovery path is covered by a targeted integration test
   and the runbook remains executable.

2. **Finish public conversion-bridge contract coverage.** Cover the remaining
   promote, demote, split, and merge outcomes through explicit bridge contracts,
   keeping RBAC, idempotency, canonical mutations, audit records, and outbox
   publication in one transaction.
   **Depends on:** `rustok-content-orchestration` bridge and the owning blog/
   forum contracts.
   **Done when:** targeted tests cover every public outcome and failure has no
   persisted orchestration state or outbox side effect.

3. **Keep the atomic richtext boundary cutover closed.** Preserve the
   `rustok-content-richtext` policy and neutral `rustok-api::richtext` types.
   Do not restore core format helpers, generic shared-node CRUD/DataLoaders, or
   caller-selected Pages formats. Pages remains on its owner-owned Page
   Builder/Fly document; a Page body never routes through richtext. Direct
   Comments writes and cross-owner conversions continue to validate with
   server-selected profiles.
   **Current evidence:** Rust policy tests cover the accepted article fixture,
   profile manifest, tree grammar, links, escaping, normalization, size limits,
   and projections. Blog, Forum, and Comments runtime storage/service/transport
   paths use the typed contract; browser typecheck and nine package tests cover
   the unversioned protocol and current grammar. The 2026-08-11 audit passed
   all nine focused `rustok-content` richtext tests after serializing the Cargo
   run.
   **Status:** complete for the backend/storage boundary. One strict validator,
   one safe HTML renderer, and one plain-text extractor serve all active
   owners; locale exists only in owner context/storage.

## Verification

- Contract tests cover every public use case.
- `npm run verify:content:orchestration` — fast guardrail for public
  orchestration contracts, route resolution, RBAC/idempotency/audit/outbox,
  canonical/alias collision rollback evidence, and documentation/registry sync.
- `cargo xtask module validate content`
- `cargo xtask module test content`
- Targeted tests for orchestration lifecycle, canonical-route recovery, locale
  fallback, and rich-text sanitization.

## Change rules

1. Keep `rustok-content` a shared contract/orchestration module; domain CRUD
   remains with its owner.
2. Update [the local README](./README.md) and [runbook](./runbook.md) with a
   public or operational contract change.
3. Update `rustok-module.toml` and consumer references when module metadata or
   shared rich-text/locale contracts change.
4. Keep richtext executable behavior here and neutral wire types in
   `rustok-api`; do not create a second richtext backend owner.
