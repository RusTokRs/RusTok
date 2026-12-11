# M7 Product Storefront localized query architecture

Status: `runtime_text_pattern_identity_order_source_complete_adapter_and_evidence_pending`.

## Decision

Keep the current owner Storefront behavior and exactly one current Product Index schema. Preserve physical
locale-keyed Index rows and close Storefront locale/search parity in the generic Index query layer with an
explicit localized-entity identity fold.

Ordinary `IndexQuery` remains exact-locale and keeps its existing stable ascending entity-ID tie-break.
Product-specific parity is expressed only through the explicit localized query contract; no second Product
routing key or Product-only SQL compiler branch is introduced.

## Owner contract preserved

`CatalogService::list_published_products_with_query` remains authoritative until retained equivalence and
cutover gates pass. Its relevant contract is:

- one result identity per Product;
- title search may match any Product translation;
- requested locale -> fallback locale result projection;
- owner placeholder behavior when neither requested nor fallback translation exists;
- Active/published/category/channel/EAV identity predicates;
- exact count over Product identities;
- ordering by the selected timestamp and Product ID in the **same** direction;
- page/per-page pagination after those identity predicates.

Product accepts up to 1022 UTF-8 bytes. Its [pattern builder](../../rustok-product/src/services/catalog/helpers.rs)
escapes literal percent, underscore and exclamation mark. The
[owner query](../../rustok-product/src/services/catalog/queries.rs) lowercases both
operands and searches all translations for the tenant using `ESCAPE '!'`.

## Generic localized identity model

The fold operates only for `LocaleMode::Required`. Its logical result identity is
`(tenant_id, schema_ref, entity_id)` while physical storage, mutation, replay, absence and freshness remain
locale-keyed.

`LocalizedEntityQuery` carries:

- the ordinary exact-locale `IndexQuery` shape;
- requested locale in `query.scope.locale`;
- canonical fallback locale;
- root-only `any_locale_filter`;
- explicit `localized_projection_fields` for requested -> fallback -> last-resort projection;
- `localized_projection_fallback`: null by default, or the first admitted locale when explicitly selected;
- explicit `identity_order_direction` for the final root entity-ID tie-break.

`identity_order_direction` defaults to `Asc` for compatibility with all localized queries created before
this capability. Validation accepts only `Asc` or `Desc`; aggregate order variants are rejected.

## Cursor and plan identity

`LocalizedCursorCodec` remains on localized wire version `3`; ordinary exact-locale cursors remain on
version `2`. The localized query fingerprint now also binds `identity_order_direction`, so a continuation
created under ascending identity ordering cannot be accepted under descending identity ordering and vice
versa. Existing localized v3 tokens from the earlier query-fingerprint shape fail closed by fingerprint
mismatch.

`LocalizedQueryPlanFingerprint` likewise binds `identity_order_direction` in addition to ordinary plan
fingerprint, fallback, any-locale predicate and localized projection roles. The explicit
last-resort policy is bound in both plan and cursor fingerprints; the default
retains its existing identity. Product uses the default null policy: the public
title and handle use the requested locale or the current site default, never the
binary-lexical anchor. The generic opt-in policy stays available to other callers.
No new joins, bind parameters, filters, schema revision or owner lookup are needed.

## PostgreSQL fold ordering

The M7 Product comparison continues to use these localized aliases:

- `t0` deterministic admitted identity anchor;
- `t1` requested projection row;
- `t2` fallback projection row;
- `t3` any-locale predicate row;
- `t4` lower-locale anti-duplicate candidate.

M8 adds one-hop `AnyLinked` on the generic fold's anchor (`t0`). This does not change
the M7 Product adapter's owner predicates or Direct serving. Projection and any-locale
search keep their separate aliases.

Grouping/de-duplication occurs before ordering, lookahead, limit and exact count. Explicit `order_by` terms
keep their own direction/null semantics. The final `t0.entity_id` tie-break uses
`query.identity_order_direction`:

- `Asc` -> `ORDER BY ... entity_id ASC` and cursor continuation `entity_id > cursor.entity_id`;
- `Desc` -> `ORDER BY ... entity_id DESC` and cursor continuation `entity_id < cursor.entity_id`.

This closes the Product owner mismatch for descending timestamp pages where multiple Products share the
same timestamp. Ordinary exact-locale SQL compilation is deliberately unchanged.

## Existing runtime and text-pattern contract

The localized compiler/decoder/runtime remains source-complete:

- `IndexQueryPort` publishes `execute_localized_query` and `PostgresIndexQueryPort::execute_localized_query` wires localized execution;
- persisted schema readiness and generic `PostgresQueryEntityAdmission` are fail-closed;
- page and exact count execute in one `REPEATABLE READ, READ ONLY` transaction;
- localized results decode only through the localized decoder;
- `FilterExpr::TextLike` is a generic bounded scalar String predicate usable inside `any_locale_filter`;
- `%`, `_` and backslash escape use PostgreSQL `LIKE` semantics;
- the reference engine mirrors those wildcard semantics.

A PostgreSQL regression pauses page execution after its snapshot is taken,
commits a deletion through the mutation store, then checks that the page
and exact count both see the original row. A new request sees no row and a
count of zero.

When a page has no explicitly localized projection fields, it reads from the
admitted identity anchor without joining the requested and fallback locale rows.
The any-locale filter and the exact count keep the same matching rules.

### PostgreSQL statement limits

The ordinary and localized query paths cap each page statement at 2,000 ms and
exact count at 1,000 ms. Snapshot readiness and localized candidate scans share
the page cap. An explicit localized request deadline can narrow the SQL budget
further, but no phase raises a shorter `statement_timeout` already set on the
connection. PostgreSQL's zero setting means unlimited; it does not disable the
Index cap. Changes are transaction-local. The PostgreSQL regression holds real
locks on schema readiness and page storage, expects typed cancellation under a
stricter session setting, and verifies both query paths recover after release.
The request deadline also gates preparation: an already expired request
does not validate or compile SQL. A preparation result that finishes after
the deadline is discarded before database acquisition.
The same deadline also covers opening the database snapshot: if the pool has
no free connection before expiry, the request returns a typed budget error
without running the page. A single-connection PostgreSQL regression holds the
only checkout, verifies the timeout, then releases it and verifies recovery.
The deadline also bounds snapshot configuration and the read-only commit.
An expired page is discarded; a commit that completes at or after the deadline
cannot make that page available. SQL phases retain their server-side timeouts.
The request also bounds waiting for readiness, page rows and exact count;
a delayed PostgreSQL reply cannot hold the caller past the deadline. The
loopback regressions hold a real database lock and pause only server replies,
then check typed timeouts for the page and exact-count phases and a successful
retry after release. A stalled count never returns the already-read page as a
partial success; with exact count disabled, the same request still reads the page.
If no time remains for synchronous rollback, dropping the unfinished read-only
transaction leaves rollback to the driver without replacing the original error.
This is not new Storefront serving admission.

## Storefront adapter blockers discovered during recheck

Three explicit parity gates remain before an owner-facing adapter can claim completeness:

1. **Search bound.** Escaping an owner-valid literal and adding surrounding wildcards
   can exceed the generic 1024-byte pattern limit. Keep such requests on Product.
2. **Search semantics.** The shadow passes raw wildcards to generic `TextLike`.
   Prove literal matching, lowercasing and deployment collation together.
   The retained raw pattern comparison covers only part of that contract.
3. **Channel-less visibility:** owner requests without a public channel admit only Products whose metadata
   visibility is unrestricted. Current `sales_channel_ids` materializes unrestricted visibility as
   membership in all current channels, so it cannot distinguish unrestricted from a restricted Product
   that happens to contain every current channel. A channel-less authoritative adapter must therefore
   fail closed until that distinction is materialized or otherwise proven by an owner capability.

For a request with a trusted current public channel ID, `sales_channel_ids` membership remains the intended
root predicate because the Product channel resolver maps unrestricted visibility to all current channels
and restricted visibility to its resolved allowed channels, under the existing freshness witness.

## Next adapter/evidence slice

The next source slice may build a shadow/evidence Product Storefront adapter only after preserving these
rules:

- requested/fallback Product fields are explicit localized projections;
- title matching preserves owner literal substring semantics across all locales;
- ascending owner sort uses ascending identity tie-break;
- descending owner sort uses descending identity tie-break;
- Active, published-only, category, EAV, channel and exact-count semantics are root identity predicates;
- Product attribute/option inputs resolve through Product-owned metadata before canonical
  `attribute_terms` are emitted;
- Taxonomy tag names are hydrated only after the Product page is fixed;
- unresolved search-bound/collation/channel-less visibility cases fail closed;
- Storefront traffic remains owner-native until retained PostgreSQL equivalence is executed and admitted.

## Retained evidence required before cutover

Evidence must cover requested/fallback/third-locale cases, cross-locale search, wildcard escaping,
duplicate locale matches, exact count, repeated equal timestamps under both ascending and descending ID
tie-breaks, cursor continuation, stale locale exclusion, readiness/admission failure, restart/replay,
channel visibility, EAV predicates, search-bound/collation behavior and current Product routing key `4`.

The Index PostgreSQL reference fixture now exercises a single-result cursor over
equal timestamps in both identity directions. A stale requested row cannot mask
a current fallback, a stale fallback cannot supply a title, and a stale match
in a third locale cannot admit an otherwise current entity. Multiple current
locale matches count once; every page retains the same exact count. Applying a
fresh requested locale restores its precedence without changing identity or count.
This tests the generic fold with a controlled admission predicate, not Product
deployment parity or mounted serving.

Linked folded paths remain separately blocked on explicit target-availability evidence.

## Source guards

- `verify-index-localized-query-contract.mjs` locks query/projection/cursor roles;
- `verify-index-localized-query-postgres-fold.mjs` locks fold compiler/decoder semantics;
- `verify-index-localized-query-runtime.mjs` locks readiness/admission/snapshot execution;
- `verify-index-text-like-filter.mjs` locks generic bounded LIKE semantics;
- `verify-index-localized-identity-order.mjs` locks explicit localized entity-ID tie-break direction and
  proves ordinary exact-locale ordering remains unchanged.

No tests, Node verifiers, Cargo checks, formatting, migrations, PostgreSQL scenarios, workflows, CI, or
`git diff --check` were executed by the implementation agent.
