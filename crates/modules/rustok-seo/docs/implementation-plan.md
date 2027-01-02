# rustok-seo implementation plan

## Static defaults persistence

The native defaults form sends only its SEO-owned changes through the
host-composed writer. The host reads the exact tenant/SEO settings and revision
from the Modules owner, overlays the supported form fields, and submits the
replacement through static lifecycle CAS and receipts. A lifecycle or settings
write that wins the revision first causes a conflict rather than being
overwritten. Dormant settings edits do not change enablement intent. Missing
crawl delay remains omitted; saving defaults does not create a robots rule.
Tenant no
longer exposes a direct writer for module settings. Source regressions cover
normalization and preservation of settings outside the form; execution remains
separate from source verification.

## FS-07 deep audit remediation — 2026-10-30 (completed)

- **Comprehensive Behavioral & Logic Audit**: Systematically verified the 6 Universal Logic Dimensions across all 52 source files in `crates/modules/rustok-seo`, 15 files in `admin`, 6 files in `storefront`, 6 files in `panel`, and `rustok-seo-targets`.
- **Preconditions & Bounds Enforced**: Added non-nil validation for `tenant_id` and `target_id` across `prepare_meta_transition`, `rollback_revision`, `list_redirects`, `upsert_redirect`, `list_sitemap_jobs`, and `sitemap_job`; enforced `revision > 0` and bounded `limit.clamp(1, 100)`.
- **Branch Completeness & Anti-Swallowing**: Eliminated silent `let _ =` error suppression in `src/services/events.rs:mark_index_cursor_repair_progress` for skipped deliveries, replacing it with explicit typed warning logging.
- **Verification Script Remediation**: Corrected single-line signature in `applications.rs` for `execute_next_bulk_job` and `execute_next_index_repair_job`, achieving 100% pass on `scripts/verify/verify-seo-bulk-batch-reads.mjs`.
- **Clippy Invariants**: Fixed `field_reassign_with_default` in `routing.rs::title_suffix_survives_truncation`.
- **Consolidation Noted**: Historical `rustok-seo/render` consolidated into `rustok-seo/storefront/src/render.rs`; historical `rustok-seo-admin-support` consolidated into `rustok-seo/panel` and `rustok-seo/admin`.
- **Verification Evidence**:
  - `cargo test -p rustok-seo`: 164/164 tests passed (154 lib unit tests + 10 integration tests), 0 failures.
  - `cargo test -p rustok-seo-admin`: 18/18 tests passed, 0 failures.
  - `cargo test -p rustok-seo-panel`: 28/28 tests passed, 0 failures.
  - `cargo test -p rustok-seo-storefront`: 9/9 tests passed, 0 failures.
  - Next.js SEO runtime fixtures: `verify:seo-runtime-fixtures` passed (all 10 D8 gates passed).
  - Remediation gatekeeper and architecture dependency guards all passed.

## Current state

`rustok-seo` is the tenant-aware SEO runtime for metadata, redirects,
sitemaps/robots, diagnostics, typed schema blocks, bulk remediation, event and
index delivery tracking, and replay control. Entity authoring remains in owner
modules; SEO admin is infrastructure control-plane only. REST and GraphQL are
additive `v1` surfaces, while Rust and Next storefronts consume the canonical
`SeoPageContext` contract.

The redirect read cache is byte-weighted and tenant-scoped. Redirect mutations
write the `SeoRedirectUpserted` / `SeoRedirectDisabled` outbox event and a
`source_kind=redirect` delivery row in the same transaction, then invalidate the
committing process after commit. Every Full/API/SSR serving runtime owns a
supervised 5-second reconciliation worker; registry-only and worker-only hosts do
not poll a cache they cannot serve. Startup reads the append-only redirect-row
count and high-water `(created_at, id)` cursor before clearing all local redirect
entries. Later rows invalidate exact tenants in batches of 256, up to 16 pages
per poll. The independent row count is compared with the number of cursor rows
processed; clock skew, late/out-of-order commits, deletion, or an oversized
backlog creates a mismatch and forces a safe full clear plus reseed. The leading
`(source_kind, created_at, id)` index supports count/cursor scans. Readiness is
healthy only after seed/clear succeeds and becomes critical while the worker is
terminal or a database/query failure is being retried. Cross-replica freshness
therefore no longer depends on local-only module-event delivery.

Source evidence now drives two independent serving contexts against one durable
change log. It proves startup seed-before-clear, exact tenant invalidation, ten
new rows consumed through multiple three-row test pages, an out-of-order row
behind the cursor forcing count-mismatch full recovery, database table outage
and automatic restart recovery, and terminal isolation where one aborted replica
is no longer running or ready while the other remains healthy. The architecture
guard locks the transaction-before-local-invalidation ordering, cursor index,
worker readiness, source evidence markers and permanent cache workflow command.
This evidence is source-complete but is not compiled verified until the targeted
Rust gate passes on the same revision.

## Owner editor cutover

Use the [SEO authoring contract](./README.md#entity-seo-authoring) and the
[platform availability contract](../../../../docs/UI/module-package-architecture.md#optional-integrations-inside-module-editors).
The shared `rustok-seo-panel` and registered target providers already exist.
Their presence establishes the support surface. Each owner editor needs its
own mount and behavior evidence.

| Editor | Current source evidence | Remaining work |
| --- | --- | --- |
| Pages | The [Leptos metadata properties path](../../rustok-pages/admin/src/metadata_properties.rs) reads and writes page-local metadata. [Next Pages](../../../../apps/next-admin/packages/pages/src/pages/pages-page.tsx) hosts page management. No shared explicit-override panel mount was found in either Pages package. | Mount the SEO section in the Pages editor in both clients and apply effective capability availability before mounting. |
| Product | [Leptos mounts the shared panel](../../rustok-product/admin/src/ui/leptos.rs) without a visible SEO enablement gate at the mount. [Next mounts a product-local card](../../../../apps/next-admin/packages/rustok-product/src/pages/product-editor-page.tsx) without that gate and edits Product translation fields. | Gate both mounts. Use the same SEO-owned explicit overrides in both clients. Reconcile existing Product translation metadata with SEO precedence before replacing any reader or writer. |
| Blog and Forum | [Leptos Blog](../../rustok-blog/admin/src/ui/components.rs) and [Leptos Forum](../../rustok-forum/admin/src/ui/leptos.rs) mount the shared panel. The [Blog parity matrix](../../../../docs/modules/admin-parity.md#blog-feature-parity-current-implementation) records Next Blog's localized owner fields. | Verify and complete effective gating and the same owner-editor capabilities in both clients. Keep canonical domain copy and fallback readers during cutover. |

1. Trace all current inputs, writes and storefront readers per target kind.
   Route explicit edits through `seoMeta` and `upsertSeoMeta` or their owner
   adapters. Preserve the owner base data, stable target IDs, exact locale,
   and precedence of retained overrides. Where owner-local metadata and SEO
   overrides already coexist, establish cutover and rollback behavior before
   removing a writer or reinterpreting saved values.
2. Verify the SEO section appears for the selected and authorized target in
   both Leptos and Next.js. For absent or disabled SEO, unsupported targets
   and denied users, verify the section and its requests disappear, stale
   writes are denied, and base editing, publishing and rendering still work.
   Exercise read-only users, locale or tenant switches and preserved values
   after re-enable. Check SEO-specific public output against the serving policy.
3. Record executed cases per owner and client before marking the cutover
   complete. Keep SEO operator coverage separate from editor parity evidence.

## FFA/FBA status

- FFA status: `in_progress`.
- FBA status: `in_progress` (`core_transport_ui`).
- Structural shape: `core_transport_ui`
- The admin package has core/transport/UI ownership and a neutral
  `HostRuntimeContext` native path; GraphQL and REST remain parallel control
  surfaces. `scripts/verify/verify-seo-admin-boundary.mjs` protects that
  boundary.
- The storefront package is a single-adapter owner fragment providing canonical
  `SeoPageContext` rendering contracts; full native/GraphQL storefront transport parity gap
  remains tracked while storefront SSR consumes the canonical context directly.
- The intended `MediaAssetReadPort` / `media.asset_read` consumer contract
  is implemented through `SeoMediaAssetReadProvider` and the host-composed
  `MediaAssetReadPort` from `rustok-media-ports`, not the Media runtime.
  If no provider is injected, even a record with a Media asset UUID retains
  its owner-supplied image fields. The shared target image contract supports an optional
  owner-provided media asset UUID, and Product forwards its canonical
  `ProductImageResponse.media_id` in authoring scope. Public Product page
  metadata and sitemap candidates instead use the owner-resolved Media public
  descriptor; a missing cover is omitted. Product social images use the same
  trusted tenant origin as sitemaps when one is configured. URL-only target
  records retain their owner-provided descriptors. Other target providers and live consumer
  execution remain required before `boundary_ready`.
  The source-locked contract and evidence are
  `crates/modules/rustok-seo/contracts/seo-fba-registry.json` and
  `crates/modules/rustok-seo/contracts/evidence/seo-media-consumer-runtime-order-smoke.json`.

### Host-provided job context (2026-12-26)

The ten worker operations now use `rustok_api::JobContextPort` through the
registered factory. The host verifies the original project and SEO correlates
the restored identity with the persisted job. The earlier evidence below
covers the previous dependency graph only.

### Selected Tenant background read — pass 2 (2026-12-25)

CodeGraph initially found eight bulk worker callers of `load_tenant_context`
and two sitemap phases calling a duplicate `load_background_sitemap_tenant`.
Both instantiated the foreign Tenant runtime. Two refreshed CodeGraph queries on the up-to-date index identify 14 direct
callers of the surviving method: ten production operations, four test
functions, and no old sitemap lookup definition. The generic selected factory
lookup is corroborated in source. The ten operations then shared
one selected `TenantReadPort`, bound by the existing TenantReadFactory in
host runtime extensions. Missing factory is rejected during host composition;
explicit isolated/embedded fixtures can supply a concrete portable port.

The request carries the exact tenant UUID, preserves the previous include-
inactive behavior, and enforces a five-second deadline both in the port
context and at the caller. A foreign response UUID fails closed. Not-found,
validation and permission outcomes retain their meaningful SEO categories;
unavailability and timeout remain retryable without copying raw provider
diagnostics into persisted job failure text. All pure locale-selection helpers
now import their canonical `rustok-api::locale` implementation directly.

At that point the normal/build SEO tree included `rustok-tenant-ports` but not the
Tenant root. At that stage native Tenant was a development dependency. Removing
the runtime exposed an implicit server-feature dependency, now explicitly
declared as `rustok-api/server` on SEO's server feature. Standalone library
check and all seven SEO hardening source checks passed; the existing sitemap
guard verifies the selected factory, ten callers, scope, deadline and no
foreign owner construction. All four selected Tenant read tests passed (exact inactive projection, missing
provider/foreign identity, bounded failure and five-second stalled provider).
The real SQLite sitemap transaction test also passed (1/1), exercising the
selected native Tenant factory and rollback on transactional event failure.
The selected server library check passed with
`--no-default-features --features mod-seo`.
Locked workspace metadata now has 93 portable and 25 runtime declaration
pairs; SEO has only Cache and Content root imports left to classify. This is
not a claim of complete SEO FBA coverage.

### Selected Content canonical route read — pass 2 (2026-12-25)

SEO now imports `CanonicalRouteResolver` and its selected shared wrapper
from `rustok-content-ports`, not the owner runtime. The existing Content
orchestration implementation and host extension identity are retained.
Both SEO canonical route operations use one selected helper and independently
verify the exact returned relative route/redirect contract. Unavailable or
timed-out provider errors remain retryable; invalid input or malformed
projection is rejected instead of being mistaken for an ordinary missing
route. The Content runtime is gone from SEO's normal/build tree, with Cache
local primitives remaining as the last declared foreign runtime. The three portable and three native route
tests, SQLite merge/demotion alias regressions, SEO error regression and
selected server/storefront SSR builds passed; the SSR graph still contains
Content through Pages, not the directly selected SEO/storefront route port.

### Selected Cache local value capability — pass 2 (2026-12-25)

SEO's redirect cache uses the same owner-native `LocalCache` and
`TenantCacheVersions` implementations from `rustok-cache-embedded`
(`value-cache` feature). This is independent process-local value storage;
the caller still owns redirect invalidation, generation validation and
fresh-source fallback. No direct Moka SDK or Cache runtime construction
occurs. Seven focused redirect cache regressions passed, including stale
coalesced fill after invalidation and continuous invalidation fallback. The
locked production graph now has no foreign runtime owner declarations
originating from SEO; its own public target and Media runtime verification
work remains separate.

## Next results

1. **Execute the source-complete multi-replica redirect cache gate.** Run startup
   count/cursor-before-clear ordering, exact tenant invalidation, more-than-one-
   batch catch-up, count-mismatch full-clear recovery, database outage/recovery,
   serving-host scoping and terminal-worker readiness on one reconciled `main`
   revision.
   **Depends on:** the permanent cache workflow or another Rust 1.96 environment
   with the SEO cursor index migration applied.
   **Done when:** the server lib test and architecture guard pass on the same
   revision, every discovered failure is fixed, and the verified revision is
   recorded without copying raw logs.

2. **Execute the D8 backend and host matrix.** Capture deployed GraphQL/REST
   parity, outbox/index before-after counters, Next robots/sitemap/metadata,
   Leptos page-context, RBAC/module gating, and replay/idempotency behavior.
   Include the `MediaAssetReadPort` success and degraded cases:
   `omit_image_metadata`, `keep_existing_seo_image`, and relative-URL proxy
   fallback. Done when required live artifacts are attached and high-severity
   parity defects are closed.

3. **Close D9 with operational evidence and owner sign-off.** Run the SEO
   backlog, partial-indexing, and replay/reindex incident procedures against
   the live packet; record redacted evidence, counters, recovery outcomes, and
   signed platform/frontend/operator review. Done when the fixture checklist
   moves from pending static seed to signed without bypassing closeout rules.

4. **Extend storefront SEO only through additive owner routes.** When a new
   Next route owner exists, add its `SeoPageContext` mapping, route matrix
   entry, semantic fallback classification, and Rust/Next fixture evidence.
   Done when no host adds a local target mapping, raw schema handling, or a
   divergent metadata precedence rule.

## Verification

- `npm --prefix apps/next-frontend run verify:seo-runtime-fixtures`
- `npm run verify:seo:fba`
- `node scripts/verify/verify-seo-admin-boundary.mjs`
- `cargo test -p rustok-server --test seo_redirect_cache_reconciliation_guard`
- `cargo test -p rustok-server seo_redirect_cache_reconciliation --lib`
- Targeted backend, outbox/index, Next, Leptos, media fallback, cursor/count/index,
  and incident runtime checks defined by the live-evidence template.

## References

- [SEO documentation](./README.md)
- [SEO replay/repair runbook](./replay-repair-runbook.md)
- [SEO operations runbook](./operations-runbook.md)
- [Host cache contract inventory](../../rustok-cache/docs/host-cache-inventory.md)
- [Runtime parity fixtures](../../../../apps/next-frontend/contracts/seo/runtime-parity-fixtures.json)

## Channel-owned public target language admission (2027-01-01)

The runtime provider context carries a neutral, request-local
`SiteLocaleAdmission` with exact project, Channel ID/slug and revision.
HTTP, GraphQL and Leptos require the selected proof for scoped page-context
requests; missing or substituted proof fails closed. The slug-only entry
point is removed. The host gives the same selected policy to all transports;
SEO does not acquire new Tenant or Channel package edges. Public target
responses are checked against the exact fallback chain, and alternates
against the enabled directory. Pages consumes that shared candidate
implementation on its metadata and route reads, with exact public landing
bindings for alternate links. Scoped explicit SEO metadata cannot change a
canonical target language. Independent authoring retains its inventory.

CodeGraph traces the next sitemap cut to `collect_sitemap_urls`, called
by both generation and current-public rebuild; diagnostics and bulk have
separate scan callers. Current persisted jobs and public files use tenant
and path only. The owner cut must bind generation and file serving to the
selected Channel identity and policy revision, keep background and live
read scopes aligned, and reject stale/foreign files rather than serving
another Channel's XML. Preserve the operator generation grant, job
receipts and existing privacy refresh fences. Owner-specific Blog, Forum,
Product and Taxonomy target fallback selection, sitemap, Translation and
independent host language remain open. The grouped locked/offline local library packet passed 510 tests: 173 API, 159 Pages, 168 SEO and 10 shared target contract cases; zero failures/ignored. Focused SEO, Pages, Channel and host context source guards plus locked FBA table passed. The selected embedded SEO/Pages/Forum/Blog server library compiled locked/offline; live database/deployment acceptance remains open.

## Selected sitemap candidate contract (2027-01-02, verification pending)

The shared target crate now carries an admitted StorageScope and either an
explicit unscoped inventory or one exact selected Channel policy. The
default comes solely from the selected policy or the neutral platform
fallback. Owners validate identical Channel ID/slug/revision and configured
locale selection against the runtime snapshot. The common bounded batch
materializer uses existing public target owner admission for each enabled
locale, retains only exact canonical route assertions, verifies complete
unique target IDs, and constructs primary/hreflang routes from exact
admitted records rather than fallback or unrelated locale copy. Blog,
Pages, Product, Taxonomy and both registered Forum providers implement
selected candidate enumeration. Product retains its actual batched public
owner; Pages checks the actual selected artifact; Forum applies its current
audience and selected canonical route owner.

Foreground generation, public refresh and background generation now call
one SEO candidate/URL collector. The collector independently rejects foreign
or disabled selected candidate identities and applies the existing noindex,
exclude, image, hreflang and origin rules. No second background sitemap scan
remains. Independent persisted generation continues to use explicit unscoped
inventory until the storage/host boundary is migrated; this is **not** a
claim of selected public sitemap serving.

Source guard and five negative mutation cases passed, Forum public
discovery/Taxonomy wiring and SEO background-worker guards passed. The
grouped Rust verification was stopped to prevent OOM while CodeGraph and
other concurrent builds consumed the local memory; resume locked/offline
tests and production owner-profile compilation under a safe resource budget.
Exact selected Forum and Pages SQLite cases and invalid receipt cases are
added, but not yet executed. No new owner dependency or production evidence
claimed.

Next implementation boundary: the canonical sitemap job/file storage
currently keys jobs by tenant and files by tenant/path; the active-job
unique index also keys tenant only. Bind job/file scope to exact admitted
project, Channel ID, revision and canonical origin. An explicit independent
scope remains distinct; missing/foreign selected proof cannot read or
queue an independent file. Update the existing operator queue and worker
restore path to re-resolve current owner policy before persisting, preserve
job receipts, one-active-job/race fences and privacy refresh, and refuse
stale policy/revision before public lookup. Use the same selected scope in
HTTP and native/GraphQL operator paths; verify two Channels, policy CAS,
separate jobs/files and stale/withdrawn provider refusal.

## Blog, Product and Taxonomy provider language selection (2027-01-01)

The shared SEO runtime now owns a single request-local route admission
selector with independent, selected and unavailable outcomes. The portable
language contract provides exact translation selection so Pages, Blog,
Product and Taxonomy do not invent their own scoped fallback grammar.
Missing or substituted policy never falls through to independent reads.
Blog retains exact selected Channel identity and publication-version fences;
Product retains single/batched projection and same handle/visibility
resolution; Taxonomy retains exact scope and ambiguous alias refusal.
Forum's public discovery, internal metadata mapper and canonical route
descriptor must be cut together next; merely filtering the final response
would leave its owner fallback and locale-bearing routes inconsistent.
Sitemap jobs and stored files remain a separate selected-Channel/revision
boundary; no publication grants are inferred from independent bulk scans.

976 distinct scoped Rust tests passed after the focused stale Blog fixture rerun; four ignored. Selected real server profile with `mod-seo,mod-blog,mod-product,mod-pages` compiled locked/offline. Locked FBA table and focused source guards passed. No PostgreSQL/live deployment acceptance is claimed.
