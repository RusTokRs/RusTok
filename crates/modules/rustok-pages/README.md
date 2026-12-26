# rustok-pages

## Purpose

`rustok-pages` owns current Fly-backed pages, localized metadata and bodies,
channel visibility, deterministic published landing artifacts and page routes.

## Responsibilities

- Provide `PagesModule` metadata, permissions and migrations.
- Own page storage across `pages`, `page_translations`, `page_bodies`,
  `page_body_drafts`, `page_body_revisions`, `page_channel_visibility`, scenario
  baselines and landing artifact tables.
- Keep exactly one editable working copy per (page, locale): the page body draft
  while the page is published (the current body keeps serving), the current body
  in every other lifecycle state. Promotion on publish/unpublish/archive folds the
  draft into the current body and preserves its revision token.
- Append every accepted body mutation (`create`, `save`, `draft_save`, `promote`,
  `restore`, `duplicate`) to the append-only `page_body_revisions` journal in the
  mutation's transaction, prune it to the newest `MAX_PAGE_BODY_REVISIONS_PER_BODY`
  rows per (page, locale), and restore journaled revisions under working-copy CAS.
- Duplicate pages into new draft pages: current bodies and channel visibility are
  copied, titles/metadata are kept, and each locale gets a `-copy[-N]` slug suffix.
  Long slugs are shortened on a Unicode character boundary to leave room for the suffix
  within the 255-character limit. The source slug does not change.
- Schedule reviewed publications: `page_publish_jobs` captures the exact reviewed
  publish command at scheduling time and a bounded sweep replays due commands
  through `publish_reviewed` as a system actor; claims take a reaper lease, so a
  worker that crashes mid-publish no longer strands its job in `executing` — the
  sweep reaper returns expired leases to `scheduled` (or fails/cancels them; see
  [`DECISIONS/2026-10-09-scheduled-page-publishing.md`](../../../DECISIONS/2026-10-09-scheduled-page-publishing.md)).
- Expose module-owned GraphQL and REST adapters.
- Accept one Page Builder body input through the typed `document` field without
  a caller-selected format or parallel serialized-content field, persist the
  canonical internal `grapesjs` invariant, and use `pages[].component` as the
  component-tree authority.
- Validate builder feature policy and optimistic page revisions.
- Provide the `pages/page_metadata` Translation target through exact locale
  snapshots, owner-local resource/source/target CAS, durable receipts and a
  content-free change cursor.
- Build, persist and serve deterministic immutable landing artifacts.
- Keep the page source and the published content apart on every read. `body` (the
  authoring document) is returned only to a principal that may save or publish that
  document: `pages:update` or `pages:publish` over the page, the same rules as the write
  paths, and the draft of a published page follows the same rule. Public readers,
  customers and read-only staff get `body: null`. Published content is the typed GraphQL
  field `landing { locale html css artifactHash }`, resolved from the artifact bound to
  the page for the effective locale and the request channel, and read through the
  versioned Pages artifact cache (see
  [`DECISIONS/2026-11-10-published-page-landing-transport.md`](../../../DECISIONS/2026-11-10-published-page-landing-transport.md)).
- Keep unpublished pages with their authors. The record of a page that is not published
  is readable only with a page authoring permission (`pages:create`, `pages:update`,
  `pages:delete`, `pages:publish`); on GraphQL every other principal, signed in or not,
  is a visitor of the request channel. The by-slug read (`pageBySlug`, REST by slug) is the
  storefront route lookup and resolves published pages only, for an author too; an
  unpublished page is read by id. On public routes, channel visibility is part
  of candidate selection: an exact-language page hidden from the request channel
  does not prevent resolution to an eligible fallback language. Canonical and redirect paths
  encode the slug as a URL query value; stored slugs and the separate slug response field remain
  unencoded. SEO uses the same formatter and decodes the Next.js path-segment form once,
  only after matching the storefront route shape without collapsing interior segments.
  Route resolution reads current slugs, aliases, redirect targets and tombstones from one
  database snapshot, so a concurrent rename cannot appear as a conflicting route claim.
- Page lists apply the same page-size bounds (1–100) for authors and visitors; totals
  count all matching pages, not just the current batch. A public list filters within
  published pages: a requested non-published status or saved-draft filter has no matches.
  Internal SEO page scans also bound their batches to 100.
- Publish module-owned Leptos admin and storefront packages.
- Supply both admin hosts with the shared built-in starter catalog. Product
  Showcase is an editorial landing that opens the live catalog through the
  [Page Builder storefront bridge](../rustok-page-builder/storefront/README.md#catalog-purchase-and-cart-bridge).
  Existing page drafts and published artifacts are not rewritten by a starter update.
- Enforce `pages:*` permissions in adapters and services.

## Channel homepages

In Pages → Homepages, select the Channel, then its shared assignments or one of its
real delivery targets. A single channel does not need a channel picker. An
assignment refers to a reviewed published page in the chosen language. The
picker searches by title or slug and shows only exact-language published
landings visible to the selected channel. It never reads editor drafts or
renders artifact HTML. The save command independently rechecks the live
publication and visibility; if a previously assigned page is no longer
eligible, it can still be cleared without selecting an invalid replacement.
Web targets
can override it, and removing that override uses the current shared assignment in
the same channel. Adding a target does not copy records or require a write to
Pages; the new target sees the shared values immediately. Changes never cross
channel boundaries. A channel with no applicable assignment keeps its normal
built-in view. Non-web targets can inspect inheritance but this workspace does not
promise a Page Builder renderer for them or expose web URL settings.

Forum has separate assignments for its homepage, category/subcategory layout and
topic layout. Each uses the same channel, target and language rules. Insert the **Live Forum workspace** block into any of the three assigned pages.
Its position in the published document determines where the current route’s
Forum workspace appears; the block stores no category/topic identity or viewer
data. Existing assignments without the block keep the live view after their
published content. Duplicate markers never duplicate the workspace. The category directory and topic feed can also be inserted as separate blocks
on the Forum homepage/category layout; they use the same authorized route and
selection state as the workspace. Unplaced thread preview/composer remain in the
workspace. On the topic layout, opening post, replies, outline/timeline, topic tags and reply composer are independent
blocks. They retain the one route-owned thread, reply cursor, numbering and draft;
the reply composer is inline at its slot, otherwise it remains the floating drawer.
Unplaced parts remain in the workspace. The breadcrumbs block works on all three
Forum page types and carries the same authorized category hierarchy and feed filters.
The new topic composer block places the single listing editor on the Forum home
or category layout, with the admitted category preselected when available. A reply
from a preview still uses the floating drawer, and layouts without a new topic
marker retain the existing feed action.
The listing header block places the current category cover, icon, localized title,
description and direct subcategories (or the forum introduction on the index)
without moving the topic feed. The topic page cannot host this listing block.
The feed filters block moves the existing search, tabs and reset controls away
from the topic list while keeping one shared selection and cursor-backed read.
Older layouts without a filter marker keep the controls with the topic feed.
The topic-only other-topics block shows up to five audience-visible discussions
from the current topic's own category, omits the current topic and retains the
original discussion return filters. It is omitted when no candidates are available.
The topic actions block places the existing share/reply controls (and available native
read-state/report controls) without changing their permission checks or duplicating the handler. In the native
storefront, the admitted workspace tracks moved parts by their resource/viewer owner:
refreshing a result retires only its previous live nodes and places the new nodes in
the same slots, while stable controls and the composer retain their state.
The Next.js host keeps one stable portal container across artifact revisions and
fallbacks; changing route-compatible target positions does not remount the Forum owner. The Forum Homepage, Forum Category
and Forum Topic starters provide editable layouts using these same slots; publish
a page and assign it under Pages → Homepages for the desired channel and language.
The localized block palette and isolated authoring canvas show which page family
accepts each Forum slot: any Forum page, home/category, or topic. Canvas labels
are only editor hints, not included in the published artifact.
New Forum assignments validate the exact released HTML for the selected route type.
Duplicate, non-empty, unsupported or incompatible Forum markers are rejected before
the Channel assignment is changed. Layouts without live markers remain valid
decoration. Because a page can be published, rolled back or rebound after assignment,
Pages revalidates the selected immutable artifact (including an authorized locale
fallback) on each public Forum section read. An incompatible artifact is omitted;
the built-in Forum view remains available and the Channel assignment is unchanged.
Republishing a compatible layout restores it automatically. Shop, Blog, Forum and
category decoration appear only if the required modules are
enabled in the selected channel. These assignments do not change Product,
navigation, checkout or existing URLs. Channel owns the stored configuration and
the revision used for updates; Pages owns the published artifact and rechecks its
tenant, channel visibility, language and integrity on every public read.
The site root, category decoration and section roots ask the host-selected
`ChannelHomepageReadPort` for the assignment. Pages does not read the Channel
settings profile. An unavailable provider or an invalid selection never enables
the single-site settings fallback. Only an unscoped tenant confirmed by Channel
as having no Channel rows may consult the host-selected Modules static settings
reader, with a bounded read and no Tenant storage fallback. A missing or
withheld provider is unavailable; absent settings or explicit disablement
produce no custom homepage.

The separate Web URLs panel uses the same revision. It configures the localized
Shop, Blog and Forum index paths and whether to display a language prefix. These
are Web delivery settings, not content assignments. Empty target values inherit
from that channel; a reserved section default can opt a target back into its
native path. Changes to the index do not change article, feed, topic or category
addresses. Mobile targets do not see or apply Web aliases.

The **Product Showcase** starter contains the combined live-catalog container.
When Commerce and Product are enabled, a draft can instead use the separate
**Categories (Shop homepage)** and **New arrivals (Shop homepage)** blocks
from the Commerce palette. Publish and assign the page to Shop to load current
Product data inside the layout. A dedicated slot takes precedence over the
old combined container; duplicates of a slot are ignored after the first,
regardless of the configured count. In the classic inspector, set **New arrivals**
to 4, 8 (default), or 12 products and save and publish the page. The old combined
container remains at 8. Reviewed publish preserves inert markers, not a catalog snapshot. Existing
drafts and publications are not rewritten, and the editor canvas does not
fetch live storefront data.

An additive Channel migration copies prior module homepage selections to the
then-default active channel per tenant. It never replaces an existing profile
or copies a legacy assignment to other channels. Where no channel records
exist, legacy single-site configuration remains readable.

## Architecture

```text
Pages metadata + Fly body (current copy + unpublished draft)
  -> validation/readiness
  -> deterministic landing renderer
  -> immutable artifact
  -> published artifact binding
  -> storefront route/cache
```

There is no block-based fallback document model, parallel JSON editor or Next
GrapesJS editor. Fresh development databases never create `page_blocks`; no
compatibility or drop migration is retained.

## Interactions

- Pages owns its lifecycle `PageStatus` DTO and storage vocabulary; the shared locale selection helper comes directly from `rustok-api`. Neither Pages nor its Storefront package imports Content runtime for these values.
- `rustok-page-builder` supplies capability contracts and rollout policy.
- `fly` supplies the current project model, validation and deterministic
  rendering. Starter writes and instantiation check the authored Fly tree before cloning,
  including layout-only slots inside typed or opaque children. The locale-independent
  check leaves shared sections linked; locale-aware operations resolve them separately.
  The fallible `clone_as_page` identity remap rejects ambiguous HTML and form IDs.
- `rustok-channel` supplies active Channel identity; Pages owns page-level channel
  visibility.
- `rustok-api` supplies tenant/auth/request contracts.
- `rustok-translation-targets` supplies the neutral owner-provider contract;
  Translation reads and applies Pages metadata only through `PageService`.
- `rustok-core` supplies module contracts and `SecurityContext`.
- `apps/server` composes the module router and GraphQL roots.
- `apps/admin` mounts `rustok-pages-admin::PagesAdmin`.
- `apps/storefront` mounts `rustok-pages-storefront::PagesView`.

## Entry points

- `PagesModule`
- `PageService`
- `PagePublishScheduler`
- `PageScheduledPublishWorkAdapter` / `PageScheduledPublishWorkRegistration` (`runtime` feature)
- `PageBuilderArtifactService`
- `PageBuilderScenarioBaselineService`
- `graphql::PagesQuery`
- `graphql::PagesMutation`
- `controllers::axum_router`
- `rustok-pages-admin::PagesAdmin`
- `rustok-pages-storefront::PagesView`

## Known Limitations / Pending Implementation

Recorded by earlier page-subsystem audits.
These are gaps in what the runtime actually does, not accepted design:

- **Page Builder engine boundary.** Health/rollout and scenario evidence now use the
  portable Page Builder contracts, as does stored artifact-envelope verification;
  native render, fixed-policy static landing and scenario evaluation now use independent
  operation contracts. Pages preview, starter preview, exact rebuild, and
  layout freshness now select independent trusted renderer and static-engine
  host bindings; the scenario evaluator also selects its registered binding.
  Withdrawal denies computation that is actually needed (freshness reports
  Unverified); it does not prevent immutable artifact reads or exact receipt
  replay. Reviewed publication and the exact transactional retained-source
  provenance also use the selected static engine. Pages has no production
  dependency on the native Page Builder root; the remaining references are
  dev-only test fixtures. Strict released Forum HTML validation uses the independent
  ports feature. Published immutable reads and rollback do not require a live
  Builder provider.
  Independent remote authoring execution remains unverified.

- **Full visual layout editing.** The layout catalog arranges references to
  shared header/footer sections around the page body. The native SSR editor
  manages this arrangement and edits plain section text; rich text, structure
  and styles still use the hydrated symbol workspace, not a full layout canvas.

- **Document CAS and receipt recovery (source only, awaiting runtime verification).**
  Save and restore use monotonically advancing microsecond working-copy tokens
  and construct their acknowledgements inside the write transaction.
  `savePageDocument` accepts an optional `idempotencyKey`; when the
  caller omits it, PageService derives a deterministic actor-scoped key from
  the normalized request. Restore uses a separate actor-scoped key bound to
  the expected working-copy revision and immutable journal revision ID.
  Both operations resolve receipts under the page write lock before CAS and
  new-write policy checks, so a lost response cannot create a second journal
  entry. The working-copy write, journal row and receipt commit together.
  Document saves also synchronize the site-symbol catalog. Public cache and
  Search updates follow public page changes.
  `pageDocumentSaveReceipt` exposes read-only recovery for explicit save
  keys. The newest 64 document-operation response snapshots per page are
  replayable; older keys remain permanent tombstones to prevent re-execution.

  The Leptos Pages builder and Dioxus host use the same receipt-backed
  `PagesBuilderFacade` save path when wired to that facade. The classic
  Next admin has no content editor or direct `savePageDocument` path:
  it creates pages (optionally with an initial document) and links to the Rust
  admin builder. Its `createPage` path now accepts a stable idempotency key;
  the create receipt reserves that key before page/slug writes and commits the
  original response with the page, initial document, journal and Events publication.
  Unpublish, archive and delete accept lifecycle keys too. Delete receipts have
  no page foreign key, retain the original owner scope, and recheck it on replay,
  so a retry can be acknowledged after the page row is gone without widening access.
  Next Admin keeps pending create/lifecycle keys in tab-scoped `sessionStorage`
  when available (with an in-memory fallback); unpublish/delete also send the
  page-list version as an expected version. Legacy callers may omit keys and
  retain their previous non-replayable behavior.
  Publish/rollback already have their own operation journals. Cross-tab merge,
  durable client reconciliation after remount across every host, mounted
  Dioxus/CSP/browser verification and the final integration audit remain pending.

  PostgreSQL locks existing page rows for aggregate updates; SQLite starts
  page-aggregate and route-history read-before-write transactions with
  `BEGIN IMMEDIATE`. PostgreSQL is the production database; SQLite is retained
  for isolated integration tests. Independent-pool PostgreSQL save/restore,
  create and lifecycle scenarios plus file-backed SQLite restore/create
  scenarios are authored but have not been executed; SQLite lock/busy behavior,
  GraphQL, SSR/CSR and browser E2E verification are still required. Create and
  lifecycle receipts intentionally survive page deletion and currently have
  no compaction policy; their volume is expected to be low, but retention
  monitoring/compaction remains operational follow-up. See
  [Pages save receipt ADR](../../../DECISIONS/2026-11-23-page-document-save-receipts.md)
  and [create/lifecycle receipt ADR](../../../DECISIONS/2026-11-24-page-create-and-lifecycle-operation-receipts.md).

  After an uncertain HTTP result (`Network`, 408, 429, or 5xx), the SSR
  Page Builder store performs one read-only lookup of the same receipt ID.
  It acknowledges the save only when that lookup returns the original stored
  response; a missing or failed lookup yields stable
  `PAGE_DOCUMENT_SAVE_OUTCOME_UNKNOWN`, maps to an unsaved draft and is
  represented as 503 rather than a client-validation failure. A receipt replay
  is fenced if the observed Pages revision has advanced beyond the stored
  acknowledgement, rather than updating the editor's surrounding state with
  a stale page snapshot. Deterministic GraphQL rejections, authentication
  failures and ordinary HTTP 4xx are **not** converted into apparent successes.
  A missing receipt still cannot prove an in-flight request will not commit.

- **Wave 2 scheduled publishing (G-3 of the 2026-10-09 audit) is implemented**: editors
  schedule/cancel a publication (`pagePublishSchedule`, `schedulePagePublish`,
  `cancelPagePublish`; REST `/api/admin/pages/{id}/publish-schedule`; admin schedule
  panel) and a Pages-owned job queue executes due schedules through the idempotent
  `publish_reviewed` command (see
  [`DECISIONS/2026-10-09-scheduled-page-publishing.md`](../../../DECISIONS/2026-10-09-scheduled-page-publishing.md)).
  Behaviour notes: the reviewed command (version, body revision tokens, review hash) is
  captured at scheduling time and replayed unchanged, so content edited after scheduling
  intentionally fails the job with `PAGE_DOCUMENT_REVISION_CONFLICT` instead of publishing
  unreviewed content — reschedule after re-review. Deterministic failures are terminal;
  transient errors retry up to 5 attempts unless a newer pending schedule superseded
  the retry. The per-job retry deadline is shared across replicas and does not change
  the requested publication time. A due candidate is re-read under the page write lock before claim;
  the publish receipt and successful job completion commit together. A malformed
  stored command fails only that job. Claimed jobs hold a lease
  (`page_publish_jobs.lease_until`, `PAGE_PUBLISH_JOB_LEASE_SECS`): every sweep first
  reaps a bounded batch of expired `executing` rows before processing a separate
  publication batch — back to `scheduled` when attempts remain
  (`PAGE_PUBLISH_JOB_LEASE_EXPIRED` records the recovery), terminal `failed` when
  attempts are exhausted, and terminal `canceled` when a newer schedule superseded the
  stranded claim — so a crashed worker cannot strand a publication forever
  (`sweep_due_publish_jobs_as_of` / `reap_expired_publish_jobs_as_of`;
  `PagePublishScheduler::metrics()` exposes `requeued_total` / `reaped_failed_total`
  counters for stranded-state monitoring). Scheduling needs `pages:publish`; execution is a
  system-actor publish whose job row keeps `created_by` attribution.
  **The queue is driven by the host scheduler.** With the `runtime` feature (enabled by
  `mod-pages` in `apps/server`) the module publishes `PageScheduledPublishWorkRegistration`
  through `rustok_runtime::ModuleWorkRegistrations`, and the server's module-work scheduler
  executes it. The adapter claims a tenant when its queue holds a due `scheduled` job **or**
  an `executing` job whose lease expired; both reaping and publishing are scoped to
  that tenant. A stranded claim is reachable without waiting for unrelated work.
  Executions are paced locally by `PAGE_PUBLISH_SWEEP_INTERVAL_SECS` (30s);
  the persisted job deadline enforces the delay between retries across hosts. Without the feature, a host must call `PagePublishScheduler`
  (or `process_due_publish_jobs`) itself; nothing fires otherwise. Runtime coverage lives in
  `tests/page_publish_scheduler_sqlite.rs` (SQLite, including the adapter claim/execute path);
  the Postgres suites and the full cargo verification matrix remain CI's authority.
- **Wave 1 of the 2026-10-09 audit is implemented** (draft saving on published pages,
  the append-only body revision journal with restore, and page duplication; see
  [`DECISIONS/2026-10-09-page-body-draft-and-revision-history.md`](../../../DECISIONS/2026-10-09-page-body-draft-and-revision-history.md)).
  Behaviour notes that come with it: draft saves on published pages no longer bump
  `pages.updated_at`, so list-level `updated_at` stops reflecting unpublished draft edits;
  inline editing of a published page now commits into its body draft (the live page changes
  only at the next publish or unpublish); restore requires `pages:update`, body
  revision history is readable under the document read rule (`pages:update` or
  `pages:publish` over the page) and never exposes stored body content; duplication copies current
  bodies only and ignores a published source's drafts. Runtime coverage lives in
  `tests/page_body_draft_and_history_sqlite.rs` (SQLite); the Postgres suites and the full
  cargo verification matrix remain CI's authority for this change.
- **Wave 3 site symbols (G-5 of the 2026-10-09 audit) are in progress**: symbol
  definitions live in the shared `site_symbols` catalog (`(tenant, locale, symbol_id)`),
  instances carry `symbolId` and expand at publish, so editing a definition and
  re-publishing re-issues every occurrence on that page
  (see [`DECISIONS/2026-10-09-site-symbols-shared-definitions.md`](../../../DECISIONS/2026-10-09-site-symbols-shared-definitions.md)).
  Behaviour notes: body saves (draft or direct) require a matching `flySymbolsRevision`
  catalog token before replacing stored definitions (definitions are site-wide immediately;
  they have no draft cycle of their own). Restore does not roll back the global catalog.
  Editor reads and reviewed publish merge the stored catalog back (store wins)
  and publish fails closed on unknown references, cycles or a definition snapshot
  newer than the saved page body. Editors must reload, save and re-review a page
  after a shared symbol changes; scheduled publishes also fail closed on drift.
  Already published artifacts update only when their page is re-published.
  Authoring page reads expose `savedDraftLocales` as a source-authorized,
  exact-locale summary of persisted draft bodies; `null` means the draft state
  was not read, not that the page is clean. Page lists expose `effectiveLocale`
  for the displayed title and slug so authoring deep links match the translation
  actually resolved by Pages.
  The authoring-only `hasUnpublishedEdits` list filter matches reviewable saved
  drafts in any exact translation before counting and paging. It does not expose
  private draft existence to public or read-only callers.
  `siteSymbolUsage` (GraphQL) reports page IDs for saved Fly bodies and assigned
  layouts, including nested symbol dependencies. `siteSymbolUsagePages` adds
  exact-locale titles from the same report. The Leptos catalog shows the report after
  saving or on demand; the unhydrated SSR workspace also offers a native GET lookup.
  Standalone Leptos admin links open an authorized read-only preview of the exact
  document locale, including the current layout and symbol catalog. The report does
  not inspect immutable historical artifacts or publish anything.
  Catalog coverage is in `tests/site_symbol_catalog_sqlite.rs`; layout usage coverage
  is in `tests/reviewed_publish_layout_sqlite.rs`. Per-instance overrides and bulk
  re-publish remain open.
- **SEO content values come from the published landing only.** The fallback description
  (used when the translation has no `meta_description`) is the visible text of the landing,
  and the primary image is its first `<img>`. An image that exists only as a CSS background
  is not picked up, and a page without a landing has neither value. An authoring view (the
  SEO editor passes no channel) reads the landing of a channel-restricted page on a channel
  that admits the page; a public route reads it on the request channel only. The record is
  tested against a reviewed publish in `src/seo_target_tests.rs`.
- **Search and the sitemap advertise only pages that have a published landing.** The search
  document of a page locale carries the text of the landing bound to that locale; the page
  body and superseded landings are never indexed. A published page without any bound landing
  has no storefront route and therefore no search document and no sitemap entry. A locale
  without a landing of its own is indexed with the page titles only.
- **There is no read-only access to authoring state.** The page body is returned only to a
  principal that may save or publish the document, and the record of an unpublished page
  only to a principal that holds a page authoring permission (`pages:create`,
  `pages:update`, `pages:delete`, `pages:publish`). `pages:read` and `pages:list` grant
  neither, because public readers and customers hold both; a read-only reviewer role would
  need a permission of its own. No Pages read decides from the role label alone; the label
  only narrows `pages:update` of a non-staff principal to its own pages, as it does for the
  save command.
- **Pages authorizes each public read.** The owner checks publication and
  channel visibility and resolves the locale binding before using the cache.
  REST, GraphQL and the native storefront share the cached immutable artifact
  by artifact ID (60 s TTL). The native storefront directory reads Pages directly.
- **`GET /api/pages/{id}/artifact` serves the standalone document.** Its
  `Cache-Control: public, no-cache` permits storage and requires revalidation.
  An ETag match returns 304 only after the owner confirms the artifact is still
  bound and visible in the request channel. The storefronts embed `landing`.
- **REST `GET /api/pages` is not a storefront transport.** It requires a token and returns
  the page record without a landing. A token without a page authoring permission reads as
  a visitor of the request channel, as on GraphQL.
- **A published page without a landing has no storefront route.** The Next route answers
  404 and the Leptos host route decision answers `not_found`. The production publish
  command always binds a landing; only the non-builder service lifecycle
  (`publish_non_builder`) produces such a page.
- **Write commands answer with the caller's read.** Create, document save, metadata patch
  and lifecycle commands return the page as the calling principal may read it, so a
  principal that may create but neither save nor publish gets its own page back without
  the body and with `document_readable: false`. This is the rule, not a gap: no response
  carries more than a read by the same principal would.
- **Draft state has no dedicated signal in the page list.** `PageBody.state` reports
  `draft` vs `current` on page detail reads only; the admin document list cannot show at a
  glance which published pages carry unpublished draft edits.
- **Only builder-format documents get drafts.** `save_document` accepts the Fly/GrapesJS
  body format only (as before), so the draft working copy exists for exactly the documents
  the builder edits; non-builder page content follows the metadata/translation write paths.
- **Body revision restore is locale-scoped and time-scoped.** Restore targets one (page,
  locale) working copy from its journal; there is no whole-page point-in-time restore, and
  rows pruned by the 50-per-(page, locale) retention window are gone.

- **The scenario-baseline revision history has no retention policy.** Every accepted baseline
  mutation (`create`, `replace`, `delete`) appends a row to
  `page_builder_scenario_baseline_revisions` (created by
  `m20261008_000001_create_scenario_baseline_revision_history`, the renamed, previously unregistered
  `m20260714_000003`) in the same transaction as the mutation, and
  `PageBuilderScenarioBaselineService::history` /
  `pageBuilderScenarioBaselineHistory` read it back (newest first, capped at 200). Nothing prunes
  the journal, so it grows with the page's review activity; a retention window is a product
  decision that has not been made.
- **The admin UI does not surface the revision history.** `rustok-pages-admin` reads the current
  baseline and the scenario release status only, so the trail is reachable through GraphQL and SQL
  rather than in the editor.
- **Reviewed publish compiles on the request task and reads its inputs twice.** The scenario
  gate and the compilation are first run before the publish transaction so the page lock is
  not held during them, and the transaction then re-reads the same inputs to confirm the
  result (`precompiled_evaluation` in
  `rustok-page-builder/contracts/page-builder-publish-runtime-review.json`). The work still
  runs on the async task, not on a blocking pool; symbol and layout expansion still runs under
  the lock; when the inputs change in between, the gate and the compilation run a second time
  under the lock. Lock-hold time has not been measured.
- **Scenario baselines captured before 2026-10-08 are migrated on read, not on deploy.** Their
  integrity hash was FNV-1a 64 and is rewritten to a SHA-256 digest the first time the row is read
  (`upgrade_legacy_baseline_hashes`). A row that is never read keeps the retired hash; that is
  deliberate, and verification still accepts the retired form so nothing is retroactively rejected.

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Platform docs index](../../../docs/index.md)

## SSR Fly browser intent receipts

The Pages SSR Fly host creates an authenticated draft session before exposing
an editable canvas. Mutating browser intents carry a stable operation ID and
are acknowledged atomically with the draft-session generation. A retry with
the same ID and same request fingerprint returns the stored acknowledgement;
a different request under that ID conflicts. The browser persists the exact
request per tab and uses a read-only receipt lookup after an uncertain response
or reload. A missing receipt is not treated as failure and is never followed by
an automatic mutation resend; the editor pauses and offers explicit recovery.

This contract applies to the strict Pages SSR host, not every direct writer or
Dioxus/Next integration. Custom draft stores must implement atomic operation
receipt support to enable editing. See the
[Pages save receipt decision](../../../DECISIONS/2026-11-23-page-document-save-receipts.md).


### Editorial Blog starter

Create a page from **Editorial Blog**, edit the headings and reorder its
featured story, topic directory and recent-articles sections. Publish the page,
then choose it under **Pages → Homepages → Blog** for the relevant channel and
Web target. Keep search and filters on the standard Blog archive; the editorial
sections link there. Installations without Channels use the Blog module’s
`storefront_home_page_id` setting.

To add the same sections to an existing page, open the **Editorial Blog**
category in the Fly block palette. It is available when Blog is enabled for
the tenant. Both insertion and drag-and-drop create complete editable sections.
Add **Search the blog** to position the search form and archive link independently.
If this block is present, the other editorial sections do not repeat the form.
Pages without it keep the existing embedded form. Search results stay on the
standard Blog archive, and a search-only page does not request articles or categories
on load. In **Blog search settings**, choose a category to send both the search
form and the archive link to that exact category. Clear the filter to restore
whole-blog search. This setting takes effect on publication and does not affect
site search or the embedded form. An invalid saved category ID does not render
an unfiltered form. Add **All articles** to place a standalone link to the
localized, unfiltered archive. It works without a search or article block and
replaces the duplicate whole-blog link beside search; category links remain.
Set **Button text** to change the label without changing the destination. Clear
the field and publish to use the storefront language’s default text again.
Add **Subscribe via RSS** to link the locale’s public Blog feed from any position
on the homepage. It neither requests articles on page load nor requires an account.
Add **Blog tags** for tags ranked by the number of public articles in the current
channel. **Number of tags** shows up to 4, 8, or 12 (the default) after publishing.
Selecting a tag opens the local Blog archive filtered by that tag.
The block reads its own directory, independent of the article and category sections.
Set **Editor’s pick** to **Automatic** or **Pinned only**. Automatic uses the
first published article in the Blog feed; pinned only shows it only if Blog
marks it as pinned. To choose a specific published article, save its slug (the
last segment of its article URL) in the same panel, or choose by title from the
24 latest published articles your Blog read scope permits. Use the title search
for older articles. It matches the displayed translation before taking up to 24
published results; submitting an empty title returns to the latest suggestions.
Searching keeps the current Fly draft and does not change the selection until
you choose an article and apply it. The suggestions are authoring aids; the storefront still checks the chosen article against its own
public tenant and channel. The manual selection
overrides both modes without changing pin state or the archive. Clear the
field and save to restore the chosen mode. If the selected article is not
public on the current channel, it is not replaced with another article.
When no feature is available in manual or pinned-only mode, the block shows an
empty message and does not reserve a card from **Latest articles**.
Set the size of **Latest articles** in the inspector: Automatic or a maximum of
1–5 articles. Automatic keeps the existing six-post feed behavior, with one
article reserved when a featured story is shown. To show articles assigned to
one category (not its subcategories), choose a category and apply it in the
same inspector. With Blog tag-list access, choose an existing tag by name and
click **Use this tag**. The editor offers up to 24 suggestions ordered by use;
it omits any slug that would resolve to a different tag in this page locale.
The picker saves the slug to the same draft field as manual entry. You can
still enter a tag name or slug, including a tag outside the suggestions.
With both filters set, articles must match both. The tag uses the same lookup as
the public archive; an unknown tag yields no recent cards, not unfiltered posts.
When the published recent feed contains a match, **All articles in this
selection** opens the archive with the tag and any chosen category preserved.
Clear only the tag field to remove that filter. Clearing the category filter
restores all categories. The saved category
does not change **Editor’s pick** or the archive, and an unavailable reference
does not fall back to all posts. When the public feed confirms the selected
category has an article on the current channel, **All articles in this category**
opens its standard archive. The category labels on editorial cards also open
the matching archive for each article. The cards show the first publication
date in the page language, using the UTC calendar day, and author names from
public profiles. Private or unavailable profiles do not hide the article.
Each **Editor’s pick** or **Latest articles** block can independently show
both fields (the default), just the author, just the date, or neither. Publish
the page to apply the setting; it does not change the archive or article pages.
In **Latest articles**, **Card layout** switches between a responsive grid
(the default) and a one-column list. It does not affect article order or filters.
In **Editor’s pick**, **Cover placement** can put the same article cover above
the text instead of beside it. In both story blocks, the cover and title open
the same article; the category still opens its archive. A story without a cover
still renders as text.
In either story block, **Article excerpt** can hide the existing summary from
its cards after publishing. It does not edit the article or affect its archive.
The embedded search form still searches the whole Blog. From an article,
**Back to all articles** opens the
archive on the locale's configured Blog index. Article URLs stay unchanged.
Archive links retain the archive when readers clear filters, return to the
first page, or select the default layout again.
In **Blog categories
settings**, choose **All levels** (the default for existing pages) or
**Top-level only**. **Number of categories** can show all eligible categories
(the default) or the first 3, 6, or 9 in taxonomy order after the depth setting.
**Which categories to show** can include all categories (the default) or only
those with an article directly assigned to them and publicly visible in the
current channel. Child articles do not count toward the parent. The article
filter runs before the display limit. Publish the page to apply these settings;
they do not change the archive or its filters.

The starter stores no Blog posts or category snapshots. **Editor’s pick** uses
the public Blog ranking. **Latest articles** is ordered by first publication date
(newest first) regardless of pins. If **Editor’s pick** is present, its story is
not repeated in **Latest articles**. The standard archive keeps its pinned-first
order and existing pagination.
The category slot reads the tenant-scoped public Blog directory in taxonomy
order, including categories with no posts, optionally restricted to root
categories. Category reads are
independent of the story slots. Sections are independently removable. If the
same slot occurs more than once, only the first valid empty slot is rendered.
The existing admin Blog widget preview remains a separate authenticated path;
the public home does not use it.
