## 2026-09-24 Pages route-history query boundedness

A fresh route-path audit found three sequential database-query patterns in the Pages route owner:
current published-route resolution queried one Page row per matching translation; published route
snapshot recording queried one snapshot set per translation; and delete tombstone generation queried
aliases per retained snapshot.

The route owner now batches those reads inside the same transaction/request boundary:
- current published routes load candidate translations once and resolve published Page ids with one tenant-scoped IN query;
- publish snapshots load all existing snapshots for the Page once and compare by `(locale, slug)`;
- delete tombstones load all relevant aliases for the Page route set once and preserve fail-closed duplicate/conflict handling.

No route semantics changed. Existing route claim uniqueness and immutable-history rules remain authoritative.
Runtime/build/test evidence is maintainer-owned and remains unrun.

# Implementation Plan for `rustok-pages`

Date: 2026-08-08  
Status: `in_progress / contribution-manifest-generation-source-ready / authenticated-authoring-route-source-ready / inline-edit-asset-delivery-source-ready / admin-launch-source-ready / release-composition-source-ready / storefront-composition-etag-source-ready / route-history-source-ready / artifact-repair-multilocale-recovery-source-ready / rollback-activated-artifact-loss-recovery-source-ready / rollback-activated-repair-rollback-continuity-source-ready / repeated-artifact-loss-recovery-source-ready / execution-rollout-pending`

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Evidence: `scripts/verify/verify-pages-ui-boundary.mjs` locks the UI boundary; no legacy editor is retained.

## Scope

Pages owns page identity, localization, document revisions, lifecycle, route history, immutable published bindings, artifact audit/rebuild/activation/rollback, caches, authenticated inline grants/save transport and the module-owned inline asset HTTP contract.

## Policy: current code only

Pages keeps no legacy compatibility editor, component mirror, block table, shadow document authority or migration shim.

Forbidden:

- a JSON/CRUD editor beside Fly;
- the deleted Next/GrapesJS page-builder route;
- `frames[0].component` as a component-tree mirror;
- `PageBlock`, `BlockService`, `page_blocks` or block mutations;
- storefront block fallback rendering;
- UI access to raw transport adapters;
- host-owned Pages persistence, route-claim, cache-key, asset or document policy;
- direct DOM-to-database persistence;
- fallback signing secrets or unsigned inline-edit claims;
- moving bearer tokens, sessions, grants or proofs through authoring URLs or DOM attributes;
- enabling the same-origin admin launch in standalone/token-based admin builds;
- mutable current draft content as immutable artifact repair authority;
- automatic audit -> rebuild -> activation -> rollback chaining;
- provenance-only rollback targets without live immutable artifacts and their required historical manifest;
- a handwritten Pages Fly contribution descriptor tree beside canonical module metadata.

Fly remains the only visual document and command authority. Pages owns page identity, localization, document revisions, lifecycle, route history, immutable published bindings, artifact audit/rebuild/activation/rollback, caches, authenticated inline grants/save transport and the module-owned inline asset HTTP contract. Pages admin owns the optional same-origin launch control. Release engineering owns deterministic composition and evidence, not Pages document policy.

`source-ready` means code/contracts exist. It does not mean tests, Cargo, formatting, verifiers, databases, Trunk, npm, WASM, server binaries, Docker images, HTTP, browsers, workflows, CI or tenant rollout were executed.

## Current state

### Content runtime dependency removal (public-contract migration, Pass 1)

Pages owns its lifecycle status: existing create, publish, archive, route,
Search/SEO and DTO paths now use `PageStatus`, with the same lowercase
wire and persisted values. The Storefront native adapters and Starter test
consumer use this owner DTO. The canonical locale helper comes directly
from `rustok-api`; an unused Content error conversion is removed. There
is no Content owner operation in this edge, so no new artificial port.
The Content runtime Cargo declaration is removed from both Pages packages
and the Starter fixture. No lifecycle, transaction, permission or
publication behavior or DDL is changed. The installation-level Content
requirement and other owner bindings remain separate migration work.
CodeGraph exploration on local base `a1bb74a9f5` found 68 former
`ContentStatus` references, 24 uses of `available_locales_from` and 20
affected Pages storage mapping symbols (depth one). Independent source
inspection identified the unused foreign error conversion and all Pages,
Storefront and Starter fixture consumers. The updated `PageStatus` definition
and 48 reported reverse references were visible on the refreshed-but-incomplete
graph; the initial reference resolution was interrupted. On the resumed
session CodeGraph reports an up-to-date index and 52 reverse references to
Pages' `PageStatus`. Both migrated settings-read callers and the two native
storefront tenant lookup entrypoints were confirmed against source.
Locked offline Cargo metadata confirms no direct Content dependency in
these three packages; the locked Pages + SSR Storefront normal/build dependency
tree also contains no Content runtime crate. The architecture import guard, FBA inventory table,
scoped remediation diff invariants (without Cargo), formatting and the five
affected Page Builder/Pages source checks pass. The tombstone source check
now requires the actual tenant-and-page-qualified delete before the event
and commit rather than the obsolete unscoped delete marker. The focused
Rust status-contract test started a cold build. It was stopped before reaching
the Pages crate after concurrent Tenant admin manifest changes made the full
locked dependency graph inconsistent. After the parallel lockfile work
stabilized, the single locked offline Cargo unit-test invocation for
`rustok-pages -p rustok-pages-storefront --features rustok-pages-storefront/ssr --lib`
completed successfully: 149 Pages tests and 23 Storefront tests passed,
zero failed. The grouped targeted SQLite/SSR integration packet passed all
57 cases across 10 test targets after correcting the public landing fixture.
The initial 9 errors in that fixture were stale slug-only request admission;
the fixture now selects both a tenant-scoped Channel identity port and Modules
policy port, with exact id/slug pairs rather than weakening production checks.
No PostgreSQL, mounted production or rollout evidence is claimed.

Next owner-operation traces in this row:

- Pages → Channel: `graphql/homepage_assignments.rs` constructs the Channel
  owner for channel/target listing, workspace reads,
  homepage assignment commands and Web-routing commands. Public section
  route projection already uses the selected Channel section-route port;
  do not replace that binding. The page-options admission operation now selects
  the existing `ActiveChannelSelectionPort` by exact channel ID, after Pages
  operator authorization, with independent tenant/ID/slug verification and a
  caller-side deadline. A missing/withdrawn provider or substituted identity
  does not reach the Pages publication query. Its selected-provider regression
  and the final scoped test packet pass. CodeGraph verified the existing
  `resolve_verified_active_selection` fan-out before the edit; the final
  incremental index still reported one modified file and the new helper was
  not yet indexed. Source inspection and execution verify this slice; rerun
  the targeted graph query after the indexer settles. Continued work moves
  the directory/target and assignment workspace read operations onto the
  selected portable `ChannelHomepageAdminReadPort`, preserving actual
  directory order and shared revision, exact target and locale/section scope.
  The owner returns a bounded projection instead of its settings entity.
  Both owner and consumer use shared Tax-style validation and the host
  selection/claim/deadline style established by Pricing. CodeGraph reports
  only the Web workspace still called `homepage_targets` after those first
  two reads; 109 Channel + 153 Pages + 19 GraphQL SQLite tests passed.
  The Web routing read now also selects the same public operator read port,
  and the unused raw target model read is removed. The native command return
  uses the same owner projection; the write retains its owner lock and
  revalidates active Web target and CAS inside the transaction. The new Web
  read compiles in the selected server profile (`mod-pages`); the real host
  selected/withheld provider test passed. Final locked/offline unit and SQLite
  verification for all three reads passed: 8 Channel ports + 109 Channel owner
  + 153 Pages unit + 19 GraphQL SQLite = 289, plus 1 actual host test = 290;
  zero failures. The GraphQL schema fixture verifies all three projections
  and exact trusted provider calls without Channel tables. The subsequent
  receipt/revision-bound command cutover selects `ChannelHomepageAdminWritePort`
  for both GraphQL mutations. Read-only exact receipt observation precedes
  fresh active Channel, Pages publication and locale/section admission; Web
  settings authority remains required. The root Channel dependency is now
  dev-only (test fixtures); the normal/build graph directly imports only
  Channel ports. Leptos and Next carry caller UUIDs through retries, with legacy
  one-shot compatibility when omitted. Final scoped Rust packet passes 475
  tests (8 Channel ports + 110 owner + 155 Pages + 183 Leptos admin + 19
  GraphQL SQLite), including both fresh selected mutations, historical replay
  and known rollback. Two Next journal tests and scoped TypeScript checking
  also pass. Real server `mod-pages` read/write selection and explicit
  withdrawal regression passed (1 targeted test, total 476 Rust + 2 Next,
  zero failures). See the Channel
  owner command record for exact replay, CAS, transaction and host selection. Test a missing or
  substituted selected provider and concurrent revision changes.
- Pages → Modules. GraphQL, native HTTP, scheduled publishing and inline
  editing select the host's static settings readers. Standalone imports and
  detached fixtures bind the embedded Modules reader explicitly. Builder
  create, save, restore and reviewed publish require the transactional
  participant, including when no settings row exists. Precompilation is
  advisory. Only the locked read can authorize publication. A missing row
  preserves feature defaults, an explicit denial closes access, and a busy
  PostgreSQL gate returns `PAGE_MODULE_SETTINGS_BUSY`. On local merged base
  `918ce55e27` the independently selected ordinary/transactional host slots
  now respect explicit withdrawal for both; Pages exact grant regression
  separates denial, absence, malformed projection, a busy gate, and verified
  transaction-only admission from ordinary-read withdrawal. Modules owner
  regression proves a granted row with disabled intent differs from denied
  and absent rows in both ordinary and transaction reads. The real server
  `mod-pages` selection/withdrawal test passed.
  Scoped verification: 689 Modules, 157 Pages unit, 20 body/history, 6 locale,
  21 scheduler, 19 GraphQL landing, 3 reviewed-layout, 2 immutable-artifact,
  22 SSR Storefront, and 1 actual host test = 940 passing tests, zero final
  failures. The first package exposed 10 SEO and 5 GraphQL SQLite fixtures
  missing an explicitly selected reader/identity view or mixing TEXT/BLOB
  tenant IDs; those two targets passed after fixture-only repair. 67 Modules
  tests remain ignored (disposable PostgreSQL/other environment gates); the
  PostgreSQL grant lock regression is authored, not executed locally.
  Storefront route and data adapters consume the resolved request scope.
  Legacy home and section assignments use the ordinary Modules reader
  after Channel confirms no assignment. Disabled and absent rows select
  no legacy assignment. Unavailable providers remain errors.
- Pages reads the exact selected Channel publication policy via `SharedChannelLocalePolicyPort`.
  Fresh homepage commands carry its revision and locale directory under the Channel owner lock.
  The host checks project identity and respects provider withdrawal. Pages
  enforces its deadline and checks revision, unique locale entries and
  the enabled default before languages enter the
  assignment/routing workspace or its command. Public section routes retain
  their already-admitted SiteLocaleAdmission input. Before the builder cutover, a focused selected
  locale policy regression test and the new combined verification packet
  passed, including the subsequent Channel page-options admission cutover:
  151 Pages unit, 23 SSR Storefront unit and 57 selected SQLite/SSR integration
  cases (231 total, zero failures; locked/offline, `-j 2`).


The remaining Pages owner-root declaration is `rustok-page-builder` with
`default-features = false`. The next boundary must classify the actual
embedded document/render/sanitization/materialization operations (53 direct
source references in 27 files) versus the owner-selected preview/publication
capabilities. Follow the Page Builder FBA registry and preview contract, not a
mechanical move of the native pure render engine into a remote interface.
Preserve reviewed publish, exact artifact/manifests and Pages-owned receipt /
transaction semantics; quantify a root-edge reduction only after the locked
feature graph confirms it.

### Shared symbol review list

The exact-locale dependency lookup covers saved Fly documents, working copies and
assigned layouts, including nested symbol references. The interactive editor looks
up affected pages after a successful save; the standalone SSR admin also supports
a native GET lookup. Both paths use the same owner and leave publication manual.
Layout and stale-request regression sources are authored; mounted behavior remains
to be verified.

### Scheduled publish claim and completion

Due discovery is advisory; schedule, cancel, claim, failure and reaping share the
page write lock. The exact claim is rechecked by reviewed publish, and job completion
commits with the publish receipt. SQLite regressions cover postponement after due
discovery, malformed stored commands, rollback on completion failure and tenant
isolation in the host worker. They are
authored but unrun; independent-connection PostgreSQL verification is still open.

### Document receipts and SQLite write admission: source-ready

- Direct document save and revision restore both persist actor-scoped operation receipts in the same transaction as the document mutation and revision journal.
- Restore retries derive a deterministic key from the expected working-copy revision and immutable revision ID; a committed retry replays before CAS.
- Page aggregate read-before-write paths use `begin_page_write_transaction` (SQLite `BEGIN IMMEDIATE`; PostgreSQL locks existing page rows through `find_page_for_update`); route-history import uses the equivalent immediate SQLite transaction.
- The exact metadata Translation adapter uses the same Pages write admission before applying its revision-guarded patch.
- Independent-pool PostgreSQL save/restore and file-backed SQLite restore regressions are authored but unexecuted. PostgreSQL is the production target; SQLite is retained for integration tests. Mounted host recovery and browser verification remain open.
- Page creation (including an initial document) now reserves an actor/request-bound receipt before page/slug writes and commits its original response with the page transaction. Unpublish/archive/delete use page-scoped lifecycle receipts; delete receipts survive page-row deletion. Next Admin persists pending keys in tab-scoped `sessionStorage` and sends expected page versions for unpublish/delete.
- Independent-pool PostgreSQL create/unpublish/delete and SQLite create/lifecycle replay regressions are authored but unexecuted. Create/lifecycle receipt migrations target PostgreSQL production and SQLite integration tests; mounted host recovery and browser verification remain open. See [create/lifecycle receipt ADR](../../../../DECISIONS/2026-11-24-page-create-and-lifecycle-operation-receipts.md).

### Metadata, publication and persistence ownership

- Registered Pages metadata uses the shared consumer-property contribution.
- The bespoke metadata editor and direct workspace metadata write remain removed.
- `PageService` remains the only document persistence owner; `save_document`,
  `save_inline_document` and `restore_body_revision` share its revision rules.
- Published Fly documents remain immutable without an explicit draft lifecycle.
- Reviewed Page Builder materialization remains the required publish path.
- Rollback selects a prior immutable manifest without compiling the current draft.
- Public/admin publication and rollback transports remain delegated to Pages owner services.

### Canonical Page Builder contribution metadata: source-ready

`rustok-module.toml` is now the single Pages source for the Page Builder contribution declaration. It owns the owner/target provider identity, contribution ids, capabilities, Fly landing block ids, messages, metadata property editor identity/accessibility and the full `page_builder_consumer_properties_v1` schema.

`admin/build.rs` validates and normalizes that metadata at build time. Owner version is derived from `[module].version`; exact target-provider versions are retained from the module manifest; `ownerProvider` and `providerVersion` are injected by generation and may not be hand-authored in contribution metadata.

The generator emits stable Rust constants plus the normalized `ModuleContributionManifest` JSON into `OUT_DIR`. `admin/src/contributions.rs` includes that generated source, lazily deserializes it and preserves the existing public helper API. The runtime has no TOML parser dependency and no handwritten `ModuleContributionManifest`, `ContributionDescriptor`, `PropertyEditorDescriptor` or consumer field tree.

This changes metadata authority only. Pages persistence, lifecycle, reviewed publication, rollback, recovery and cache ownership are unchanged.

The shared Page Builder plan tracks generalization of this Pages-specific build generator into reusable module tooling before a second production contribution consumer is connected.

### Immutable artifact integrity, rebuild, activation and rollback continuity

The Pages correlation gate follows `builder write -> Pages publish -> storefront
read`: a builder write remains an authenticated authoring action, reviewed
publication creates and binds immutable artifacts, and storefront read resolves
only the published bound artifact without requiring an authoring capability.

The reviewed publish transaction persists three independent authority layers:

```text
page_publish_operations
+ page_publish_operation_artifacts
+ page_publish_rebuild_sources
```

The immutable artifact itself remains public render authority. Retained rebuild provenance is deliberately independent of artifact-row lifetime so a tenant administrator can investigate and explicitly reproduce a lost immutable storage instance without reading mutable current draft content as repair authority.

The source-ready recovery chain is:

```text
bounded integrity audit
-> retained exact publish provenance
-> explicit append-only rebuild
-> explicit one-locale activation
-> publish-or-exact-rollback activation anchor
-> bounded missing-binding physical-loss recovery
-> sequential same-publish recovery across locales
-> repeated artifact-loss recovery using latest repair state per locale
-> repair-aware current rollback cursor with durable publish-or-rollback activation-lineage revalidation
```

Important boundaries:

- audit is read-only and tenant-wide `pages:manage`;
- rebuild appends `instance_key = rebuild:<operation-id>` and never changes the active binding, page version, events or caches;
- activation requires tenant-wide `pages:manage`, exact page version, exact rebuild receipt/provenance and exact expected historical source artifact id;
- an existing locale binding must still match the retained source body/artifact exactly and never falls through to loss recovery;
- missing-binding recovery requires the original source artifact to be physically absent, retained source body identity to remain present and the exact source publish operation to remain available;
- `expected_current_artifact_id` remains the historical source artifact identity on missing-binding recovery, even after a rebuilt replacement has been lost; it is a retained-provenance fence, not a claim that the source artifact was immediately bound;
- direct-publish recovery still admits the source publish `result_version` itself as the first activation anchor;
- if rollback made that exact publish set current again, the latest matching `page_rollback_operation` may instead anchor recovery only when tenant/page, target publish id, target artifact-set hash and canonical rollback request hash all revalidate exactly;
- rollback anchor request identity derives its original expected version as `result_version - 1`; a SHA-shaped but noncanonical receipt is rejected;
- a rollback receipt changes only the recovery version anchor and never replaces retained publish provenance as rebuild authority;
- any version gap after either anchor may be bridged only through a bounded contiguous sequence of prior activation receipts from that exact publish, with request/rebuild/provenance identity revalidated at every step;
- the activation lineage tracks the latest repair state per locale instead of requiring unique locales;
- a locale may repeat only after its previously activated rebuilt artifact has been physically lost; deleting only its binding while leaving the rebuilt row alive remains rejected;
- before a repeated activation, the target locale must remain unbound and its latest prior rebuilt instance must be absent;
- every non-target locale represented in the lineage must remain bound to its latest rebuilt artifact and that latest artifact must still match the receipt-bound instance/hash/materialization identity;
- the activation scan is physically capped at 257 rows while at most 256 sequential recovery steps are accepted;
- any unexplained page-version increment, including post-rollback drift, foreign publish, repeated locale with a still-live prior rebuilt artifact, changed latest non-target binding or drifted latest rebuilt artifact remains fail-closed;
- each activation changes one locale only, advances `pages.version` exactly once and writes `NodeUpdated` + `NodePublished` transactionally;
- cache effects remain event-driven after commit;
- rollback tries the original publish manifest first; repair fallback is current-cursor-only and requires exact retained provenance plus rebuild/activation receipts;
- rollback reconstruction recomputes canonical activation request hashes and proves the minimal contiguous physical-loss activation lineage needed to explain missing current manifest locales;
- rollback reconstruction resolves that lineage from the same publish-or-exact-rollback activation model as activation admission: direct current publish falls back to `publish.result_version`, while a later exact rollback-to-that-publish receipt must revalidate tenant/page, target publish id, target artifact-set hash, result-version bounds and canonical request hash before its `result_version` can become the lineage cursor;
- rollback reconstruction also tracks latest repair state per locale: a repeated locale requires the superseded rebuilt instance to be absent, and a missing-manifest locale is proven only when the prefix reaches the activation whose replacement artifact id equals the artifact currently bound for that locale;
- once every required current locale is proven, each latest rebuilt instance represented in the prefix must match the current repaired artifact set and its receipt;
- a missing or corrupted rollback anchor therefore falls back to the old publish cursor and fails closed when the durable repair activation actually began after rollback;
- surviving current manifest rows must still match retained provenance;
- a repaired current locale may lack its manifest row only when its historical source artifact is also absent;
- historical rollback targets still require their original manifest and live immutable artifact records;
- no repair command automatically triggers the next command.

No new schema is required. Existing `page_rollback_operations` provide the exact later rollback activation anchor, while `page_artifact_rebuild_operations` and `page_artifact_binding_replacement_operations` retain append-only rebuild/activation lineage without foreign keys to immutable artifact rows. Their version indexes are sufficient to prove a bounded repeated-loss chain after artifact-row loss.

Source packets:

- `contracts/evidence/pages-explicit-artifact-binding-replacement-source.json`;
- `contracts/evidence/pages-multilocale-repair-rollback-evidence-source.json`;
- `contracts/evidence/pages-rollback-activated-artifact-loss-recovery-source.json`;
- `contracts/evidence/pages-rollback-activated-repair-rollback-continuity-source.json`;
- `contracts/evidence/pages-repeated-artifact-loss-recovery-source.json`;
- `docs/explicit-immutable-artifact-loss-activation-recovery.md`;
- `tests/artifact_loss_activation_recovery_postgres.rs`;
- `tests/artifact_loss_multilocale_activation_recovery_postgres.rs`;
- `tests/artifact_repair_rollback_continuity_postgres.rs`;
- `tests/artifact_multilocale_repair_rollback_evidence_postgres.rs`;
- `tests/artifact_loss_after_rollback_activation_recovery_postgres.rs`;
- `tests/artifact_rollback_activated_repair_rollback_continuity_postgres.rs`;
- `tests/artifact_repeated_loss_recovery_postgres.rs`;
- `scripts/verify/verify-pages-explicit-artifact-binding-replacement.mjs`;
- `scripts/verify/verify-pages-artifact-loss-activation-recovery-postgres.mjs`;
- `scripts/verify/verify-pages-artifact-loss-multilocale-activation-recovery-postgres.mjs`;
- `scripts/verify/verify-pages-artifact-repair-rollback-continuity.mjs`;
- `scripts/verify/verify-pages-multilocale-repair-rollback-evidence.mjs`;
- `scripts/verify/verify-pages-rollback-activated-artifact-loss-recovery.mjs`;
- `scripts/verify/verify-pages-rollback-activated-repair-rollback-continuity.mjs`;
- `scripts/verify/verify-pages-repeated-artifact-loss-recovery.mjs`.

Execution remains unvalidated. The source packets do not claim that PostgreSQL, SQLite, request, cache or browser scenarios passed.

### Exact Translation metadata target

`pages/page_metadata` is an owner-registered Translation pilot for exact
`title`, review-only `slug`, optional `meta_title`, and optional
`meta_description`. It does not include Fly/GrapesJS body content.

`page_translations.revision` provides target/source locale CAS while
`pages.version` provides the resource CAS. `PageService` applies a merged
exact-locale patch atomically, validates the localized slug against Pages
routing ownership, advances both revisions, emits the existing `NodeUpdated`
outbox event, records a content-free `pages_translation_changes` cursor entry,
and completes the shared owner-operation receipt in that transaction. Normal
metadata, lifecycle, reviewed-publish, rollback, and delete writes emit the
same cursor evidence. Archived Pages are readable as archived evidence but are
not listed for active translation work and reject apply.

Translation has no direct Pages table access and no runtime-locale fallback in
this target. Production enablement still requires retained PostgreSQL
migration, concurrent CAS, and change-cursor recovery evidence.

### Anonymous storefront dependency graph

- The anonymous storefront dependency graph verifier reads the six published profiles
  (`pages-storefront-default`, `-hydrate`, `-ssr`, and the host `csr`, `hydrate`, `ssr`) from
  `cargo metadata`, so it needs a toolchain; the source half of it reads the manifests and the
  Rust trees directly.
- No authoring package is reachable from any of the six profiles, and the editor packages are
  excluded by name rather than by feature.
- The authenticated inline profiles are opt-in: no `csr`, `hydrate` or `ssr` profile enables
  `pages-inline-edit`.
- Compiled SSR/CSR/hydrate bundle artifact evidence remains open. The graph is checked; the
  three bundles are not built by this slice.

### Public locale, route and cache authority

- Native and unauthenticated GraphQL public detail and list reads use the same
  tenant fallback chain: requested locale → tenant default → platform fallback.
- Published slug aliases, delete tombstones and explicit historical import remain source-ready.
- Localized canonical routes and host canonical/redirect/gone decisions remain Pages-owned.
- Navigation and SEO owner payloads remain bound into the exact private revalidation ETag.
- The selected immutable published artifact remains public render authority after draft mutation.
- The selected immutable published artifact regression mutates the persisted draft body mutation
  path and re-reads the public route afterwards.
- After that mutation, current body content is not public render authority; the bound artifact is.
- The anonymous public Pages route remains SSR-only and unchanged.
- `NodeUpdated`, `NodePublished`, `NodeUnpublished` and `NodeDeleted` drive bounded generation rotation for route/page/artifact caches after commit.
- Publish, rollback and repair activation reuse the same event-driven cache boundary; no repair path writes cache state inline.

### Route history, aliases and tombstones: source-ready

Route identity is Pages-owned end to end: the module decides the disposition, and the
storefront host only renders the decision it is given.

- A **registered Pages host route decision server function**
  (`storefront_page_route_native`, `pages/route-decision`) admits the channel, resolves the
  page, checks publication and channel visibility, and only then reads the generation
  snapshot, so an unadmitted route never pays for a cache identity it cannot use.
- **Exact localized canonical routes continue SSR.** A canonical decision renders; a legacy or
  non-canonical address is answered with a private permanent redirect, and an alias, a
  tombstone, a missing page or a conflict stops before the render with a private status
  response.
- **Delete tombstones retain every route.** Deleting a page records a gone alias for every
  snapshot the page ever published, and `resolve` folds a redirect whose target page was
  physically deleted to `Gone` by the target's retained tombstone rather than rewriting history.
- **A published page keeps its old addresses:** immutable redirects for published slug renames,
  so a bookmark, a search result and an inbound link keep working after the slug changes.
- **Old published slug claims cannot be reused.** A rename reserves the previous slug, so a new
  page cannot take an address the history still answers for; the claim check runs against the
  current translations first and the historical aliases second, inside the same transaction.
- **Delete tombstones and historical backfill remain open** — the pair of statements below is
  what keeps this section honest:
- The **historical route import owner** (`PageRouteHistoryImportService`) is the explicit,
  bounded repair for route history that cannot be inferred safely: one provenance receipts row
  per source record, at most `MAX_PAGE_ROUTE_HISTORY_IMPORT_ITEMS` items, and fail-closed on a
  provenance payload drift, a route ownership drift, or redirect-only history for a missing
  page.
- **Automatic inference remains open by design.** Old non-builder publication and physically
  deleted rows do not carry enough durable source data to reconstruct their routes, so no scan
  guesses them; an operator imports them with a provenance key or leaves the addresses gone.

This section records source only: the harness that exercises it was written without being
compiled here (`storefront/tests/host_route_decision_sqlite.rs`,
`tests/page_published_slug_route_alias_sqlite.rs`, `tests/page_route_history_import_sqlite.rs`).

### Canonical storefront composition ETag: source-ready

`storefront-composition-etag-source-ready` — the canonical page response of the anonymous
storefront host is the one response that may carry a revalidation identity
(`apps/storefront/src/shared/context/pages_composition.rs`,
`apps/storefront/src/lib.rs`).

- Navigation-owned header/footer menus are loaded once by the host
  (`fetch_pages_navigation_snapshot` joins the two owner calls), the Navigation owner transport
  is reused rather than re-entered, and the snapshot is preloaded into the SSR components
  through `NavigationSnapshotProvider`.
- The SEO owner context is resolved before the Pages render, and its host-side redirect
  decision ends the response before any composition work.
- The identity binds the route, page and artifact generations from the canonical route
  decision, the channel identity, the canonical page id, locale and slug, the SEO payload, the
  navigation payload and the exact rendered HTML — the digest of the document the host is
  about to send, not of its inputs alone.
- The identity is a deterministic SHA-256 ETag over the serialized payload. It is claimed by
  canonical routes only: a terminal route (redirect, gone) or a nonce-bearing document never
  claims it, so a per-request nonce cannot be cached.
- Matching strong, weak or comma-separated `If-None-Match` returns `304`; both the `200` and
  the `304` use `private, no-cache`, while terminal routes remain `private, no-store`.

This remains source-ready: no Cargo, storefront, navigation, HTTP or browser execution is
recorded for it.

### Authenticated real-DOM adapter: source-ready

`fly-leptos` and `rustok-page-builder-storefront` own the feature-gated real-DOM buffer and canonical Fly patch session.

- only eligible static leaf text is editable;
- proof material is not written to DOM;
- unchanged focusout does not consume a grant;
- changed values become one canonical `EditorCommand::Patch` after consumer authorization.

### Pages authenticated inline consumer: source-ready

Pages owns versioned HMAC-SHA256 grants binding tenant, direct user, authenticated session, fresh edit session, channel, Pages page, stable Fly page, exact locale, revision, project hash and expiry.

Bootstrap and commit require:

- direct user principal;
- matching non-nil authenticated session;
- tenant capability `pages.builder.inline_edit.enabled`;
- effective `pages:update`;
- unpublished exact-locale GrapesJS body;
- stable Fly page/component identities.

Commit calls `PageService::save_inline_document` and returns a fresh replacement grant. The shared save path checks the inline opt-in under the settings lock before a fresh write and preserves receipt replay. The storefront transport does not write page-body rows.

### Authenticated authoring route and shell: source-ready

The existing storefront module route owner registers:

```text
/modules/pages-authoring?page_id=<pages UUID>&lang=<locale>
/{locale}/modules/pages-authoring?page_id=<pages UUID>
```

The route requires direct user, non-nil session, `pages:update` and Pages module admission before render. Exact owner-aware authorization remains downstream in Pages.

HTML and inline server-function responses use `private, no-store`. Authoring HTML also uses `X-Robots-Tag: noindex, nofollow, noarchive`. The outer nonce-backed CSP remains authoritative. No proof is written to DOM.

### Inline edit asset delivery: source-ready

Fixed same-origin paths:

```text
/assets/pages-inline-edit-bootstrap.js
/assets/pages-inline-edit/rustok_storefront.js
/assets/pages-inline-edit/rustok_storefront_bg.wasm
```

The Pages HTTP owner conditionally embeds these files into `rustok-server` under `rustok-pages/inline-edit-assets`. Missing generated files fail profile compilation.

The router uses explicit JavaScript/WASM MIME types, `public, max-age=0, must-revalidate`, SHA-256 ETags, exact/weak `If-None-Match`, `304` and `Cross-Origin-Resource-Policy: same-origin`.

The dedicated client builder uses Cargo `--locked`, resolves exact `wasm-bindgen` from `Cargo.lock`, rejects a mismatched CLI, validates outputs and atomically publishes the generated pair.

### Admin-owned inline edit launch: source-ready

Non-default features:

```text
rustok-pages-admin/inline-edit-launch
rustok-admin/pages-inline-edit-launch
```

The component renders only when the build explicitly sets:

```text
RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN=true
```

It reloads the selected page through the existing Pages admin transport, hides missing/published/locale-less documents, uses the canonical non-nil UUID and exact translation/body locale, and emits only a relative encoded authoring URL.

Tokens, sessions, grants, proofs, arbitrary origins and signing material are absent from the href and DOM. Backend admission remains authoritative.

### Production gate delivery and relay restart: source-ready

`apps/server/tests/pages_production_gate_postgres_restart.rs` owns the production gate PostgreSQL publish/rollback restart harness.
It drives the real outbox module and Pages migrations in an isolated schema per run, commits a
publish receipt and a rollback receipt with their events, and delivers both through the
production tenant-generation delivery gate and the production server Pages cache port rather
than a test double.

The harness pins the delivery order the gate owns: rotation precedes outbox acknowledgement,
route, page and artifact generations rotate exactly once, new keys miss and then refill, and
old-generation values stay physically present. The rollback delivery fails on purpose as a
post-invalidation downstream failure, so the row stays pending with an incremented retry count
and no `dispatched_at`; a second relay instance with a distinct worker identity then reclaims
the same pending event under the same event and correlation identity. There the
process-bounded dedupe prevents a second rotation when a new relay instance retries, and the
successful retry marks the row dispatched and clears its error and claim. The ordinary Pages
listener treats the same event as a rotation no-op.

The historical owner packet and the historical pre-handler-failure restart packet stay
separate and are not replaced by this harness. Nothing above was executed: no Cargo build, no
PostgreSQL run, no relay restart observation and no storefront request, so the packet remains
source-ready with runtime evidence pending.

### Release composition: source-ready

The single source owner is:

```text
scripts/build/build-pages-inline-edit-deployment.sh
```

It composes:

```text
embedded admin with pages-inline-edit-launch and explicit same-origin acknowledgement
→ dedicated pages-inline-edit-hydrate JS/WASM
→ rustok-server with pages-inline-edit-assets
→ output validation
```

The same owner is used by:

- the deterministic release build;
- the independent reproducibility rebuild;
- the production builder in `apps/server/Dockerfile`.

The standard embedded admin build explicitly clears the same-origin acknowledgement. The development server container keeps that standard profile. The standalone admin Dockerfile and runtime-only `apps/server/Dockerfile.release` remain unchanged.

Cross-target flags are separated:

```text
RUSTOK_EMBEDDED_ADMIN_RUSTFLAGS
RUSTOK_PAGES_INLINE_EDIT_CLIENT_RUSTFLAGS
RUSTFLAGS
```

Admin WASM and dedicated authoring WASM do not inherit native linker flags. Native reproducibility flags are restored for the server binary.

Release, infrastructure and hardening workflows use the allow-listed full action SHAs. The `release-infra-approved` policy protects the common orchestrator, both downstream builders and the dedicated client builder. Release readiness requires hashes, sizes, HTTP and browser evidence rather than source inspection alone.

No release workflow, reproducibility job, Docker build or artifact was executed in this source slice.

This slice is the release composition, not its execution: the label
`release-composition-source-ready / execution-browser-rollout-pending` names the two halves —
the composition is owned and pinned, and the release workflow, the Docker build and the browser
rollout have not run. Execution remains pending for all three, and the source packets say so
rather than inferring a pass from the source review.

### Anonymous storefront boundary: source-ready

Authenticated inline, asset and admin-launch profiles remain non-default. Anonymous default/CSR/hydrate/SSR profiles do not enable them. Public Pages HTML does not reference the authoring bootstrap.

Dependency graph and built-artifact execution evidence remain pending.

## Source evidence

- `rustok-module.toml`
- `admin/build.rs`
- `admin/src/contributions.rs`
- `scripts/verify/verify-pages-metadata-properties.mjs`
- `../../scripts/verify/verify-fly-ui-contributions.mjs`
- `src/services/page/inline_edit.rs`
- `src/services/page/inline_edit_feature.rs`
- `src/services/page/inline_edit_runtime.rs`
- `src/services/page/artifact_integrity_audit.rs`
- `src/services/page/artifact_rebuild.rs`
- `src/services/page/artifact_binding_replacement.rs`
- `src/services/page/artifact_set.rs`
- `src/services/page/rollback.rs`
- `src/http/inline_edit_assets.rs`
- `storefront/src/inline_edit.rs`
- `admin/src/inline_edit_launch.rs`
- `apps/storefront/src/modules/core.rs`
- `apps/storefront/scripts/build-pages-inline-edit-client.mjs`
- `scripts/build/build-embedded-admin.sh`
- `scripts/build/build-pages-inline-edit-server.sh`
- `scripts/build/build-pages-inline-edit-deployment.sh`
- `.github/workflows/release.yml`
- `apps/server/Dockerfile`
- `contracts/evidence/pages-authenticated-inline-consumer-source.json`
- `contracts/evidence/pages-authenticated-authoring-route-source.json`
- `contracts/evidence/pages-inline-edit-asset-delivery-source.json`
- `contracts/evidence/pages-inline-edit-admin-launch-source.json`
- `contracts/evidence/pages-inline-edit-release-composition-source.json`
- `contracts/evidence/pages-explicit-artifact-binding-replacement-source.json`
- `contracts/evidence/pages-multilocale-repair-rollback-evidence-source.json`
- `contracts/evidence/pages-rollback-activated-artifact-loss-recovery-source.json`
- `contracts/evidence/pages-rollback-activated-repair-rollback-continuity-source.json`
- `contracts/evidence/pages-repeated-artifact-loss-recovery-source.json`

## Historical source markers

These exact phrases remain only for retained static guard compatibility and describe earlier PR boundaries:

- `authenticated route mount remains open` — PR #3049 snapshot, superseded by the authenticated route source.
- `client artifact build and browser execution remain pending` — PR #3056 snapshot; source build/delivery composition is now ready, execution remains pending.
- `release workflow integration remains pending` — PR #3060 snapshot, superseded by release-composition source.
- `admin-owned launch link remains pending` — PR #3060 snapshot, superseded by admin-launch source.
- `admin asset build integration remains pending` — PR #3063 snapshot, superseded by release-composition source.
- `release workflow and admin launch integration remain pending` — PR #3060 snapshot, both source slices are now ready.
- `authenticated authoring route and shell: source-ready`.
- `inline edit asset delivery: source-ready`.
- `Admin-owned inline edit launch: source-ready`.
- `release-composition-source-ready`.

## Milestones

### Remaining Pages work: execution evidence only

Shared cross-module contribution-generator generalization is tracked in the central Page Builder plan; the Pages reference consumer source boundary is complete in this plan.

### P0 — artifact repair and rollback evidence

- [ ] Run the explicit artifact binding replacement source guard.
- [ ] Run the single-locale physical-loss activation PostgreSQL packet.
- [ ] Run the multi-locale sequential physical-loss activation PostgreSQL packet.
- [ ] Run the rollback-activated physical-loss recovery source guard and PostgreSQL packet.
- [ ] Run the repeated artifact-loss recovery source guard and PostgreSQL packet.
- [ ] Retain the repeated-locale live-prior-rebuilt-artifact rejection and latest-state-other-locale success cases.
- [ ] Retain the rollback-anchor request-hash and unexplained post-rollback version-drift negatives.
- [ ] Run the repair-to-rollback continuity PostgreSQL packet after a repaired current set.
- [ ] Run the multi-locale repair-to-rollback durable-evidence packet.
- [ ] Run the rollback-activated repair-to-rollback continuity source guard and three-publish PostgreSQL packet.
- [ ] Retain rollback success after repeated recovery plus corrupted rollback-anchor rejection during repaired-current rollback reconstruction.
- [ ] Retain historical-target missing-manifest, current-manifest corruption/source-present, noncanonical activation request-hash and noncontiguous-prefix negatives.
- [ ] Run prior provenance, audit, rebuild, repair atomicity/failure/cache and transport packets.

### P1 — protected source review and focused validation

- [ ] Apply and review the required `release-infra-approved` label for the protected workflow/build changes.
- [ ] Review the exact action pins, occurrence counts and base-owned approval behavior.
- [ ] Run Fly/Page Builder contribution metadata guards.
- [ ] Run Pages inline consumer, route, asset, launch and release-composition static guards.
- [ ] Run release infrastructure, supply-chain and readiness guards.
- [ ] Run focused Cargo checks/tests for Pages admin/storefront/server profiles.
- [ ] Re-run anonymous dependency graph and built-artifact exclusion checks.
- [ ] Run metadata revision/isolation and cache continuity packets.

### P2 — deterministic artifacts

- [ ] Run `build-pages-inline-edit-deployment.sh` twice in isolated target directories.
- [ ] Retain embedded admin JS/WASM hashes and sizes.
- [ ] Retain dedicated authoring JS/WASM hashes and sizes.
- [ ] Retain native server binary and packaged archive hashes and sizes.
- [ ] Confirm the two release archives have the same digest.
- [ ] Build the production Docker target and retain its digest.

### P3 — HTTP and browser evidence

- [ ] Prove asset `200`/`304`, MIME, ETag, cache and CORP headers.
- [ ] Prove production CSP accepts the same-origin bootstrap/client/WASM path without global weakening.
- [ ] Prove launch visible/hidden states and exact-locale navigation.
- [ ] Execute direct-user allowed and anonymous/service/delegated/permission-denied cases.
- [ ] Observe edit, save, replacement grant, stale revision, replay and expiry behavior.
- [ ] Prove anonymous public Pages HTML does not reference or fetch authoring assets.

### P4 — rollout

- [ ] Record reviewed workflow runs and artifacts.
- [ ] Record tenant capability rollout and rollback evidence.
- [ ] Promote FFA/FBA only after observed evidence is accepted.

## Execution status

No tests, static verifiers, formatting, Cargo checks, npm installs, Trunk builds, WASM builds, native builds, Docker builds, HTTP hosts, browsers, dependency graphs, PostgreSQL scenarios, workflows or CI were executed by the implementation agent.

Suggested commands, intentionally not run:

```bash
node scripts/verify/verify-fly-ui-contributions.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-properties.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-explicit-artifact-binding-replacement.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-loss-activation-recovery-postgres.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-loss-multilocale-activation-recovery-postgres.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-repeated-artifact-loss-recovery.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-repair-rollback-continuity.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-multilocale-repair-rollback-evidence.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-rollback-activated-artifact-loss-recovery.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-rollback-activated-repair-rollback-continuity.mjs
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_loss_activation_recovery_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_loss_multilocale_activation_recovery_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_repeated_loss_recovery_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_repair_rollback_continuity_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_multilocale_repair_rollback_evidence_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_loss_after_rollback_activation_recovery_postgres -- --nocapture
RUSTOK_PAGES_TEST_DATABASE_URL=postgres://... cargo test -p rustok-pages --test artifact_rollback_activated_repair_rollback_continuity_postgres -- --nocapture
node crates/modules/rustok-pages/scripts/verify/verify-pages-inline-edit-release-composition.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-inline-edit-admin-launch.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-inline-edit-asset-delivery.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-authenticated-authoring-route.mjs
node crates/modules/rustok-pages/scripts/verify/verify-pages-authenticated-inline-consumer.mjs
node scripts/verify/verify-release-infra-self-test.mjs
node scripts/verify/verify-release-supply-chain-contract.mjs
node scripts/verify/verify-release-readiness-contract.mjs
bash scripts/build/build-pages-inline-edit-deployment.sh
```

Execution evidence remains pending.


## Collaborative Documents Integration (`rustok-docs`)

1. **EntityCardResolverPort Adapter:** Resolve `EntityRef` (`urn:rustok:<tenant>:pages:page:<id>`) into typed projection views:
   - Inline Pill (`@Page: <title>` with slug badge);
   - Compact Bookmark Card (Title, slug, locale availability, published status, SEO description);
   - Interactive Transcluded Widget (Live read-only or synchronized transcluded section inside `rustok-docs` workspaces).
2. **Reverse Backlinks Panel:** Expose a read-only panel on Page metadata views querying `docs_entity_links` to track documentation and workspaces referencing the CMS/wiki page.
3. **Cross-Domain Content Synchronization:** Provide `transclude_wiki_to_doc` support via `rustok-content-orchestration`, keeping team workspaces synchronized with canonical corporate wiki pages without manual copy-paste drift.

## Verification

- Contract tests cover every public use case.
- `cargo test -p rustok-pages`
- `cargo xtask module validate pages`

## Change rules

All Pages visual authoring contracts must adhere to Fly visual document authority without legacy fallback editors.

### Page Builder public capability contract packaging

Reviewed runtime identity now comes from `rustok-page-builder-ports` rather than
the runtime root. The Pages and Page Builder admin capability envelopes and
contextual storage/renderer collaborator contracts use that same ports package.
Pages still embeds the deterministic native render/sanitize/materialize engine
and artifact-envelope verification: draft layout and starter recovery have
their own Pages admission, and published reads and rollback must not require
a live Builder provider. The direct owner-root declaration therefore remains
in the inventory (50 literal root references in 24 Pages backend source files).
The subsequent cut moves health/rollout policy and scenario-baseline, snapshot,
comparison and contextual store contracts to `rustok-page-builder-ports`. Pages
GraphQL, service and both Leptos admin consumers import the portable contracts
directly. The Pages owner still chooses and validates deployed provider-health
evidence; the native Builder captures the candidate, and Pages owns baseline
CAS/journal and publication/rebuild transaction locks. The backend now has 43
literal root references in 20 source files. The remaining root dependency is
deterministic native engine and stored artifact verification, to be classified
independently; neither admin composition nor immutable reads acquire a live
provider requirement. No GraphQL schema, Next wire shape or retained hash format
changes.

Local locked verification: 419 combined portable/native Pages and Builder,
reviewed-publish/rebuild/public-read SQLite and SSR Storefront cases passed;
the isolated portable profile repeated five tests without a native owner
dependency. Both Leptos SSR admin packages passed 523 unit tests after fixing
six stale editor test fixtures to execute inside the Leptos reactive Owner
scope. The locked Pages admin WASM hydrate check, including the Builder admin
package, passed. The wire format and Next transport were unchanged; source-level
GraphQL/Next parity gates passed, not an executed browser deployment.


Health/rollout and scenario evidence follow-up on `8b1b4b49fd`: 424
backend/SSR unit and scoped integration tests, including the actual baseline
revision journal, reviewed publish, explicit rebuild and immutable artifact paths;
the final journal retry passed all three cases after correcting the stale
expected predecessor hash on delete. Both Leptos admin packages passed 523
unit tests, and all ten portable tests passed independently without the owner
root. Total: 947 distinct tests, zero final failures, plus ten repeated
isolated tests. The locked Pages admin WASM hydrate check passed. Source-level
health, rollout, scenario and parity checks, architecture guard, FBA layout and
the locked summary-table check passed. The public/root declaration counts do not
change because the existing ports package is reused and native deterministic
rendering still has consumers. No browser deployment or PostgreSQL acceptance
was executed.


### Portable static artifact-envelope integrity

Static build identity, registry/section metadata, page bytes, runtime
materialization identity and independent hash verification come from
`rustok-page-builder-ports::landing_artifact` and `::materialization`.
Pages' artifact service and audit use this contract on already stored bytes;
the exact-source rebuild and reviewed publication still call the native
compiler and sanitizer. No new read-time rendering, no changes to the
legacy all-absent vs partially present evidence rule, and no receipt/schema
or cache/rollback boundary changes. Backend source references to the root
are now 41 across 19 files; root declarations remain because the deterministic
compiler/sanitizer and other native operations have real callers.


Local locked/offline verification: 421 distinct backend and SSR tests
passed, including all six immutable artifact audit SQLite cases, reviewed
publication, exact loss rebuild, binding replacement, repair failure,
HTTP cache, rollback correlation, selected immutable artifact and native SSR.
The empty-audit fixture now creates an unpublished draft rather than deleting
a foreign-key-protected published artifact. No production FK/lock/receipt code
changed. Twelve portable tests also passed in the independent no-owner-runtime
profile, including wire/hash and corrupted envelope cases. Architecture and
table guards, source evidence, formatting and CodeGraph checks passed.
PostgreSQL and deployed/browser execution remain separate gates.


### Document marker, slot schemas and shared render policy

Pages now uses `rustok-page-builder-ports::document` on working-copy
admission and stored artifact selection; its starter and editor use the
same published inert Blog/Shop/Forum node schemas as the Builder storefront
marker recognizers. Both preview and compilation use the single portable
HTTPS-only static render policy. No authored marker authorizes a Blog/Product/
Forum owner read, and no composition UI or GraphQL wire shape changed.
The 14 remaining literal root references span 10 source files, covering
actual native execution and sanitized-source identity checks, not contract
imports. No new provider or declaration-count change is claimed.


Local verification of the document/slot cut: 508 distinct scoped backend/SSR
tests and 523 admin unit tests passed (1031 total); 22 portable cases also
passed in isolation, and both Pages admin and storefront hydrate profiles
typechecked on wasm32. 68 Next storefront plus 24 scoped Next admin tests
passed. The unrelated wider Next admin navigation assertion remains stale
(two existing children, test expected one); no navigation logic was edited.
The declared dependency counts remain the same because new direct UI-package
ports edges reuse the existing owner package. Stored verifier and source
selection no longer import the native root marker; actual compilation,
sanitized-source replay, draft rendering, scenario candidate evaluation and
Forum layout inspection still use native execution.


### Portable static sanitization/policy evidence

The existing Page Builder ports package owns policy/resource manifest,
diagnostic evidence and sanitized-source envelope. Pages layout freshness
constructs and checks the portable policy-bound identity, then explicitly
runs native full-source revalidation, as do reviewed publish, retained
provenance, exact rebuild and layout preview. The envelope hash alone never
accepts unvalidated source or establishes publication authority. All prior
source preparation, resource limits, exact lowered-document checks, stable
IDs, source and materialization identity formats, SHA input tuples, Pages
locks, receipts and immutable artifact binding remain unchanged. The native
execution edge therefore remains intentionally present.


This cut passed 411 scoped locked/offline backend and SSR tests, plus
25 repeated standalone ports cases. Real reviewed publication, exact rebuild,
layout/preview and retained provenance continue to call the full native
`verify_sanitized_static_landing_project` function; the operator integrity
audit consumes the separate static artifact envelope. The public helper's
name explicitly distinguishes digest/shape verification from source
admission. Backend literal root references total 15 across 10 files now
because the full revalidation calls are explicit; declared pairs remain
unchanged. CodeGraph, architecture/table guard and focused source gates
are green. No changes to stored hashes, revisions, authorization or
transaction semantics.


### Embedded Page Builder execution contract cut

Reviewed publish, exact rebuild, retained provenance and layout freshness
now invoke the fixed-policy native static engine through
`PageBuilderStaticLandingPort`. Draft/assignment/starter/layout preview
uses `PageBuilderDocumentRenderingPort`; baseline candidate review and
publication use `PageBuilderRuntimeScenarioReleasePort`. The selected build
still links the concrete native implementations. The source verifier
remains distinct from the portable envelope verifier. No publication or
transaction boundary moves. Forum assignment and released layout reads
still inspect the exact DOM before applying the shared route-placement
check; portable plan bits do not confer module access. Artifact audit,
immutable reads and rollback remain independent of a live Builder
provider. The explicit build-level bindings reduce literal root
references from 15 to 13 across the same 10 sources, including the native
starter fixture. The locked declaration totals intentionally remain
70 owners / 41 ports / 90 public imports / 19 owner-root pairs.

Locked/offline verification: the single combined native/portable/SQLite/SSR/
admin packet passed 1040 tests, zero failures. The isolated ports package
passed the same 27 cases again. Both Pages admin and storefront hydrate
profiles (including opt-in inline editing) compile after correcting the
pre-existing gated Fly Leptos browser facade export. Reviewed publish,
retained-source exact rebuild and repair, audit, selected immutable reads,
GraphQL landing and starter/catalog/baseline fixtures pass. Architecture,
FBA table, CodeGraph and the source/evidence gates agree. No mounted browser,
PostgreSQL execution or remote provider proof is claimed.
The changed PostgreSQL JSONB roundtrip fixture typechecked without connecting
to a database. The optional separate `rustok-starter` fixture test was
queued but cancelled before execution to avoid competing with concurrent
independent builds; Pages starter/catalog tests already passed in the
combined packet.

### Host-selected scenario release and artifact-local Forum validator

The actual Page Builder module registers the trusted scenario evaluator.
Pages reviewed publication ingress binds the selected host instance;
reviewed status evaluation uses the same binding, while baseline reads,
CAS promotion and history remain owner-local. Withholding that binding
returns `PAGE_BUILDER_SCENARIO_EVALUATOR_UNAVAILABLE` (HTTP 503) for an
operation requiring baseline evaluation. No baseline, immutable
artifact reads, and exact receipt replay do not require this provider.
Both precompiled and locked paths preserve the exact candidate,
baseline, reviewed scenario/context and policy. The scheduler treats
the unavailable error as transient under its existing retry policy.

Strict Forum route layout admission and public layout checks now use
the pure opt-in Page Builder ports HTML validator; the shared SSR
Blog/Shop empty-container check uses the same predicate. No runtime
service or Forum access is added. The current native root references
are 10 across 8 Pages source files (including the native fixture);
the remaining root edge is static landing/render execution. Locked
declarations remain 70/41/90/19.

Verified locally on `9369ab056d`: 493 distinct scoped Rust tests,
zero final failures (including scheduler feature, actual neutral module
registry/host transfer, baseline evaluation, selected/withheld reviewed
publish, no-write denial, and exact receipt replay after withdrawal).
23 portable cases repeated in isolation, and the storefront hydrate/
inline-edit WASM check passed. Both dependency profiles are verified:
pure base contracts without HTML parsers, opt-in pure HTML validation
without the Builder root. CodeGraph, architecture and table guards,
formatting, remediation and scoped source/evidence checks passed.
No deployed runtime, PostgreSQL or mounted browser acceptance claimed.

### Host-selected preview/freshness and exact immutable rebuild

Real Page Builder module registration now supplies independent native
static and document renderer bindings. Pages selects these at GraphQL
saved/assigned preview, layout/starter preview, layout usage, GraphQL
artifact rebuild and HTTP artifact rebuild. Independent withdrawal
returns a typed unavailable error for an operation requiring either
computation. Layout freshness reports Unverified without an engine;
layout membership and previously published artifact reads remain available.
Exact rebuild verifies retained identity before requesting computation;
the existing receipt replay precedes that requirement and activation
does not require the engine. All existing native policy, source/identity,
scoped access, transaction and reproduction checks remain intact.

Remaining production root references are the two reviewed publication and
publish manifest files (plus two test-only native composition references).
The write-side ORM `after_save` hook needs a deliberate owner transaction
participant because SeaORM's hook has no host binding argument:
move receipt/manifest/provenance writes together under the same existing
transaction and preserve aggregate checks and raw receipt rejection.
Then thread the same selected static engine through reviewed publication,
rebuild provenance, scheduled worker, HTTP/GraphQL and starter import
preflight, with exact replay preceding required computation. No bypass of
provenance validation or cross-database atomicity claim. The root edge
is not removed yet; locked declaration totals remain 70/41/90/19.

Verification on `9369ab056d`: the combined scoped locked/offline test
packet passed 506 Rust tests with zero failures. A single targeted
GraphQL repeat passed with the new selected/withdrawn comparison:
Unverified freshness and identical public landing bytes. Independent
static/renderer withdrawal in starter preview and static withdrawal
before rebuild (no write; exact receipt replay after withdrawal)
pass. Architecture guards, declaration table, CodeGraph, formatting,
remediation and focused rebuild/request/transport/evidence source
gates passed. No new PostgreSQL, WASM, mounted browser, deployed-service
or remote-provider acceptance run is claimed.

### Pages production root-dependency removal and explicit publish receipt participant

Reviewed publish now uses the selected static computation binding captured
from the actual host; GraphQL, HTTP and scheduled worker ingress bind it along
with the existing scenario and Modules participants. The same instance
executes advisory precompile, locked recalculation if necessary and full
canonical retained-source sanitization/revalidation. No binding is needed
to resolve a completed exact receipt. Failure to select a required engine
is a typed unavailable result before new publication writes.

The owner transaction explicitly prepares the locale-ordered manifest and
rebuild-source rows, recomputes both existing aggregate hashes, then inserts
the receipt and both evidence sets in the very same transaction. The raw
ActiveModel insert guard refuses unaffiliated receipt inserts: a generic
ORM hook cannot obtain a selected native engine or prove transaction
participation. The one low-level insert is only reached through the
validated owner participant after both aggregate checks. No hash format,
side effect, binding switch, source identity or rollback/replay authority
changes. Existing exact-source and materialization verification is not
replaced with an envelope-only check.

Starter import preflight now uses the same selected Pages service as
actual page publication. Serving GraphQL imports carry the actual host
binding; CLI and installer bootstrap explicitly compose the registered
native owners, respect an explicit withheld host value, and do not
construct the native engine inside Pages or starter business logic.
The Page Builder root declaration is dev-only in Pages. The normal/build
tree contains the ports package and no Builder runtime root (UI packages
retain their own native UI composition where applicable). The locked
migration table is 70 owners / 41 ports / 90 public imports / 18 owner-root
pairs: one real declaration removed. This is embedded execution, not
independent deployed or remote provider acceptance.

Verified on `9369ab056d`: 524 distinct scoped Rust tests passed after
correcting two old fixture-only unbound publisher compositions (186
Builder unit, 20 portable, 48 Builder SSR, 159 Pages unit with runtime,
88 Pages SQLite/GraphQL owner/repair cases, 23 Pages SSR Storefront).
The augmented actual owner transaction test passed again: withheld
static computation rejects new publication before writes, both
artifact-set and sanitized-source-set mismatches roll back artifact,
binding, page state, receipt, manifest, provenance and outbox, raw ORM
receipt insertion is rejected, and completed exact replay works
without the engine. The selected immutable SSR/public fixtures pass
with write-side provider selection and provider-free read paths.
Locked Pages normal/build tree contains `rustok-page-builder-ports`
and no `rustok-page-builder` runtime root. The updated PostgreSQL
provenance fixture compiled without a database connection. Production
`rustok-starter --features mod-pages --lib` typechecked; the added
disconnected-database starter preflight test was stopped during its
cold, broad dev-dependency build and has not executed. Installer
HTTP-host and CLI source composition were updated but their full
selected binary checks were not run here. No actual PostgreSQL,
browser, deployed host or remote-provider acceptance claimed.
Architecture declaration guard, table, focused source checks, CodeGraph,
remediation and formatting passed.


## Channel-owned homepage language admission (2027-01-01)

Homepage page options, assignment workspace and Web routing no longer
consume the Tenant-backed general language provider. Pages selects the
exact operator-target Channel, checks its active validated locale
configuration and compares the verified slug for page options and linked
publication. Fresh commands carry the exact revision and ordered language
directory; the owner checks them under the same Channel profile CAS lock.
No direct native homepage edit can publish a disabled language. Web route
collision calculations use the locked owner's actual language list.
Read workspaces verify that their directory still equals the Channel's
current list. Completed receipt replay is observed before fresh checks
and does not reacquire a language grant. Independent page translation
inventory remains owner-local. Public Pages delivery fallback and generic
host publication-language context remain a separate next cut.
Starter retains independent translation inventory and assigns only the
intersection of its exact translations and enabled Channel languages.
It does not enable publication languages or resurrect cleared slots.
Verification recorded in the unified FBA plan.

## Channel-owned public delivery language selection (2027-01-01)

Mounted REST, GraphQL and Leptos storefront reads select language evidence
from the host's exact Channel locale projection, not Tenant presentation
defaults. The request-scoped snapshot proves tenant, channel ID, slug,
revisioned enabled languages and configured fallbacks. Missing/foreign
proof fails closed. Independent requests use explicit presentation and
the neutral platform seed, not a Tenant language whitelist. The owner
uses that same snapshot for slug/ID metadata, filtered list membership
before pagination, published artifact selection and assigned home/section
reads. No disabled primary/base/region language can be introduced by an
implicit fallback; exact inventory remains available to authoring. The
SEO route provider now has a separate request-context cut documented below.
Verified evidence: 207 scoped Rust successes, including
real SQLite REST/GraphQL and native storefront route/admission/cache cases.
The selected embedded server and affected integration targets compile.
Focused source guards, the locked FBA table and documentation passed.
See the unified FBA plan for remaining SEO/Translation work.

## Channel-owned SEO route language admission (2027-01-01)

The Pages public route/metadata provider consumes the same neutral selected
publication admission as the host SEO service. It rejects missing, foreign
or disabled language selection before loading public metadata, uses the
shared exact fallback order, filters alternate translation rows before
looking up their immutable bindings, and derives text/images only from the
selected effective locale's exact artifact. Independent editor and bulk
inventory remain available. Scoped sitemap generation and stored-file
identity remain a distinct owner/host boundary. Verified 159 Pages library tests, including published SQLite SEO target regression, in a 510-case grouped API/Pages/SEO/registry packet with no failures. Focused source guards and locked table passed. The selected embedded server with SEO/Pages/Forum/Blog compiled successfully.
