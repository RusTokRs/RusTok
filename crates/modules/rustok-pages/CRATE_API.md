# rustok-pages / CRATE_API

## Public surface

- Modules: `controllers`, `dto`, `entities`, `error`, `graphql`, `http`, `migrations`, `openapi`, `provider_health_binding`, `search_projection`, `services`, `module`.
- Types: `PagesModule`, `PageService`, `PageBuilderArtifactService`, `PageBuilderScenarioBaselineService`, `PageRouteService`, `PageRouteHistoryImportService`, `PagesProviderHealthAuthority`, `PageCacheInvalidationEventHandler`, `PageSearchProjectionSource`, `PagesError`, `PagesResult<T>`.
- Core DTOs: `CreatePageInput`, `PageBodyInput`, `PageTranslationInput`, `PublishPageInput`, `RollbackPageInput`, `SavePageDocumentInput`.

## Public modules

`controllers`, `dto`, `entities`, `error`, `graphql`, `http`, `migrations`, `openapi`, `provider_health_binding`, `search_projection`, `services`, `module`.

## Platform Capability Bindings

- **Core Module Registration**: Exposes `PagesModule` implementing `RusToKModule` (slug `"pages"`) and `MigrationSource`.
- **Page Services**:
  - `PageService`: Manages page creation, localization, template bindings, inline editing, draft updates, and status transitions.
  - Bind `PageService::with_module_settings_host` for builder commands, or
    `with_module_settings` with an explicit embedded participant for imports.
    An unbound service can still read ordinary pages. Builder writes require
    the Modules grant in the caller's transaction. Only an absent record
    selects defaults. The locale policy port remains a separate read.
  - `PageBuilderArtifactService`: Compiles and audits deterministic landing artifacts for storefront rendering.
  - `PageBuilderScenarioBaselineService`: Manages scenario baselines for visual regression testing and release readiness.
  - `PageRouteService` & `PageRouteHistoryImportService`: Handles canonical page routes, aliases, and redirects.
  - `MenuService`: Exact-locale navigation menus and item hierarchies.
- **Cache & Search Integration**:
  - `PagesCacheReadRuntime`: Stores immutable artifact versions after the owner resolves a public binding.
  - `PageCacheInvalidationEventHandler`: Settles invalidations on the retiring Outbox-to-Iggy route.
  - `PageSearchProjectionSource`: Feeds search indexing with localized page content.
- **Provider Health Authority**:
  - `PagesProviderHealthAuthority`: Verifies visual builder provider health and deployment identity.

## Domain Collaborations

- **`rustok-page-builder-ports`**: Reviewed publication runtime identity, shared capability envelopes, scenario policy and immutable artifact/materialization verification; the Pages admin supplies the contextual store and preview renderer.
- **`rustok-page-builder`**: Native deterministic document parsing, source sanitization/revalidation, actual candidate capture and rendering; not an independent serving binding.
- **`rustok-content`**: Shares locale resolution and canonical route formatting.
- **Events** publishes lifecycle changes from the page transaction. Shared SQL operation receipts remain a separate dependency.
- **`rustok-seo-targets`**: Registers page entity metadata as an SEO target.

## Primary public types

- `PagesModule`
- `PageService`
- `PageBuilderArtifactService`
- `PageBuilderScenarioBaselineService`
- `MenuService`
- `Page`, `Menu`, published artifact entities
- `PagesError`, `PagesResult<T>`

## Current document contract

- `PageBodyInput` accepts a localized Page Builder JSON value through its sole
  `document` payload field. It has no caller-selected format and no parallel
  serialized-content field; Pages persists the canonical internal `grapesjs`
  invariant.
- `pages[].component` is the component-tree authority.
- Page metadata, channel visibility and the Fly document are Pages-owned data.
- Metadata patch and page duplication acknowledge the accepted snapshot inside
  the owner transaction. They do not require another read grant to acknowledge
  the mutation. Duplication copies current source documents only when the actor
  can read their authoring source, and never copies working drafts.
- Public slug lookup filters for published pages visible in the request channel
  before ranking locale candidates. Without a channel, only unrestricted pages
  are eligible. Authoring reads may resolve across channels. The response
  preserves the requested locale and uses the locale that owns the matched slug.
- Published storefront output is selected through immutable landing artifacts.
  Homepage, category decoration and section-home reads resolve an exact channel
  and language and prefer the matched Web target's assignment. Otherwise the same
  channel's shared assignment applies. Other channels are never considered.
  A copied legacy assignment may still use its original publication fallback.
  Current explicit assignments require a bound publication in their chosen language.
- `pagesHomepageChannels` and `pagesHomepageWorkspace` expose actual channels,
  targets and the available sections to Pages managers.
  `setPagesHomepageAssignment` changes one slot at the observed Channel-profile
  revision. The Channel owner locks the record, checks target ownership and
  preserves unrelated settings; Pages validates the public page and language.
- There is no public block entity, block service, block DTO or block mutation.

## Layout selection contract

`pageTemplateKeys` exposes exact-tenant, exact-locale layout keys to authenticated
`pages:create` principals. It returns only virtual `default` without `pages:manage`;
non-default keys, full records and arbitrary layout composition require `pages:manage`.
`previewAssignedPageLayout` instead checks access to the page source and its exact
translation before composing the assigned layout; the caller cannot supply a layout
key. Admin clients recheck their explicit selection immediately before creating a
page, without silently substituting `default` on errors. REST and GraphQL creation validate every exact translation
locale against the chosen non-default layout, with Pages management
permission and the same catalog locks as deletion on PostgreSQL and
SQLite. Duplication validates the copied locales and layout under the
same rule. The virtual default needs no catalog row. PostgreSQL selects
READ COMMITTED before reading or reserving create receipts; SQLite may
return a busy error under contention. Non-default assignment fails
closed on MySQL.

The former GraphQL opt-in field is removed: deploy the server and admin
clients together. Durable create receipts remain replayable for the same
actor and exact input, including receipts from the former unchecked mode;
historical receipt matching never admits a new write.

A metadata patch assigning a **different non-default layout** requires
`pages:manage` and validates every existing and newly added translation
locale in the page transaction. Both metadata patches and approved
translation applications check the current non-default layout before
adding a locale. The checks hold the same exact-locale catalog locks as
deletion. Editing an existing translation without changing its layout
does not require repairing a legacy assignment; operators may explicitly
switch to the virtual default. No successful metadata write publishes
or replaces an existing landing artifact.

Existing free-form assignments are not rewritten; new creations and copies
cannot introduce one. Checks validate existence, not a catalog revision.
Reviewed publish still checks every published body locale.

`pageLayoutAssignmentOptions(pageId[, tenantId])` reads the current
assignment, page version, and exact translation locales in one snapshot.
It lists the virtual default and, for managers, only catalog keys present
in every page locale on a supported database. The same ownership and
published-page permission checks as the metadata write apply. Assignment
uses `patchPageMetadata` with the observed page version and no translations
or channels; the write still checks the exact catalog entries transactionally.

The management query `previewPageTemplateDocument(key, locale, document)`
reads layout membership and shared-section bodies from the same exact-tenant,
exact-locale database snapshot. It sanitizes the projection without saving
the supplied body or changing a published artifact.

`previewPageLayoutAssignment(pageId, key, locale, expectedVersion)`
returns a static HTML comparison (or null when no Fly body is saved for the
exact locale). It checks the same assignment authority plus Pages read
access, rejects a stale page version or unavailable alternative, and reads
the exact saved draft or current body and exact-locale layout/sections from
the same read snapshot. It accepts no authored body or catalog definitions
and does not save, lock for a later write, or publish anything.

Layout previews and reviewed publication allocate deterministic section IDs
without taking component IDs (including opaque imports), authored HTML anchors,
or provider form IDs from the page body.

`pageTemplatePublishedUsage(key, locale, after)` reports live translations
assigned to the exact layout, with UUID cursor pagination. Managers can
inspect `compositionState` without writing anything. It compares the
retained published source with the same released body composed using the
current layout and exact-locale shared sections. Unpublished drafts are
not read. `DIFFERENT` calls for review and republication, `CURRENT` means
the compositions match, and `BLOCKED` means the current composition cannot
pass the source-policy checks. Unavailable or incompatible publication
proof, or a released body that no longer matches the recorded revision,
reports `UNVERIFIED`. This does not claim that runtime output, draft edits or
storefront caches are up to date.

## Starter catalog contract

`PageStarterService` and the `pageStarters`, `pageStarter`, `savePageStarter`,
`updatePageStarterMetadata`, `instantiatePageStarter`, and `deletePageStarter` GraphQL operations expose a
tenant-local library. Listing merges built-ins and tenant records by key (tenant
wins), orders by key, and filters category case-insensitively. A
`pageStarters` selection without `contentJson` reads only tenant metadata and
revision columns. Selecting `contentJson` (including under an alias or
fragment) reads the body and its metadata from the same row. The schema and
catalog filtering rules are identical for both selections. Catalog access
requires an authenticated tenant-wide Pages grant; writes require `pages:manage`.
Saving checks key and default layout key syntax and whether Fly can clone the
document; instantiation reissues component identities. This is not full
render/readiness validation, and layout existence is not resolved without a locale.

Tenant rows carry an opaque UUID revision; built-ins have a null revision. A
save with no expected revision creates a tenant row (including an override of a
built-in); update and delete require the last observed token. Stale, missing,
or concurrently replaced rows fail with `PAGE_STARTER_REVISION_CONFLICT`.
`updatePageStarterMetadata` requires the observed tenant starter revision.
It updates the name, category, description, suggested layout key, and
optionally the cover without rewriting the document. For `thumbnailUrl`,
omission preserves the stored value, null clears it, and a string must be
a public HTTPS URL without userinfo (up to 1024 bytes). The full GraphQL save
validates newly supplied URLs too. Catalog responses omit unsupported legacy
values without rewriting them; copying a starter still copies its stored
metadata. The server does not fetch cover URLs and the admin links to them
only on explicit open.
It cannot create or override a built-in. Suggested layout keys are checked for
syntax, not availability. Deleting an override reveals the built-in.

A starter body stores references to shared sections, not their definitions
or catalog revision. Writes (including raw API saves and copies) discard
embedded catalog projections. Catalog reads, including `contentJson`, omit
both fields from older rows without rewriting them; the rest of the body and
its starter revision remain unchanged.

`instantiatePageStarter` also compares
`expectedRevision`: null selects a built-in and a UUID selects that exact tenant
revision. Instantiation requires the intended page locale. An unlinked starter's
embedded symbol catalog and revision are discarded; a linked starter receives the
current exact-locale site catalog and token, and unresolved references fail closed.
Because this returns the full authoring catalog, linked starters additionally require
`pages:manage`. If the catalog changes before page creation, the page save CAS
rejects the stale document. `instantiate_starter` is only a raw clone helper, not a
safe substitute for the locale-aware selection flow. The built-ins include the six formerly local admin presets; title input
is page metadata and does not rewrite the preset's example content. The additive
migration backfills existing revisions from row IDs; stop old writers while
migrating and deploying, since old binaries cannot honor the CAS contract.

`previewPageStarter(key, expectedRevision, locale[, layoutKey])` is read-only.
It resolves the exact observed starter and locale in one read snapshot. If
`layoutKey` is omitted or `default`, it shows the body; otherwise it requires
tenant-wide Pages management and the exact tenant/locale layout used for new
pages on PostgreSQL or SQLite. Its sections and linked symbols are resolved
from the same snapshot. The suggested layout is never applied implicitly.
With `pages:manage` for linked starters, it checks direct and nested references
reachable from every page of the starter, with no fallback locale. A missing
dependency yields `{ html: null, missingSectionKeys }` (sorted and deduplicated),
never an incomplete preview or section definitions. Otherwise `missingSectionKeys`
is empty and `html` is a static inert document with a stylesheet-hash CSP, no
network sources and `form-action 'none'`, embedded in an empty-sandbox iframe.
The preview creates neither a page nor a working copy and cannot authorize a
subsequent write.

Every starter body write and instantiation validates the Fly page structure
before cloning: the project needs at least one editable page, valid distinct
declared page IDs, and a root component in each page. A declared kind must be
`page` or `starter_preset`; omitted kind retains the Fly page default. Layout
templates, standalone section symbols, and unknown or malformed kind markers
are rejected rather than being cloned into Pages. This check is independent
of exact-locale shared-section resolution.

`copyPageStarter` inserts a new tenant starter from the exact selected
`sourceKey` and `expectedSourceRevision` (null selects a built-in). It
requires tenant-wide Pages management and catalog read access. The caller
supplies a new key and name; category, description, thumbnail, suggested
layout key, and the starter body are copied from the server-read source
snapshot, without embedded shared-section definitions. Built-in destination keys are reserved, and an existing tenant
destination is never overwritten. The copy has a new identity and revision.
This does not instantiate a page, alter a shared symbol, or write the source.

`savePageStarterFromPage` creates a new tenant key from the persisted exact-locale
working body (draft if present, otherwise current), requiring `pages:manage` and
source access. It rejects built-in keys, existing keys, missing or non-builder
bodies, and strips the site's embedded symbol definitions and revision while
retaining references. It returns the captured locale, state and body revision;
no unsaved editor state is included. Source page and body are read in one
snapshot; the returned revision identifies the captured body, which can
change again before the starter is saved. The suggested
layout is copied by key and is not checked for locale availability.

`replacePageStarterFromPage(input, tenantId)` reads the same saved exact-locale
body, but changes only an existing tenant starter's document, whether or not
that row overrides a built-in. A built-in alone cannot be replaced. The
required `expectedRevision` prevents overwriting a changed or recreated row;
a successful replacement issues a fresh starter revision. The key, name,
category, description, thumbnail and suggested layout remain unchanged.
No page or shared symbol is written or republished. Both interactive admin
surfaces offer this action on the source page, separately from creating a
new starter and editing catalog metadata.

`pageStarterEditorDocument(key, locale[, expectedRevision, tenantId])` returns
`{ revision, contentJson }` from the same tenant row for a Pages manager with
read access. A supplied revision pins the read; omission reads the current
saved row for explicit comparison. Neither mode opens a built-in, updates a
row, or silently switches a pinned read to the current revision. Existing page-shaped blueprints
open as Fly `StarterPreset` without allocating a page or remapping its nodes.
The editor replaces any embedded symbol definitions with the selected
locale's current definitions for linked previews. Missing references can
be removed using the layer tree even when preview cannot render.

`savePageStarterDocument(input[, tenantId])` requires the same management
scope and a non-null observed revision. It validates the editable Fly
blueprint (including linked definitions in the chosen locale), discards
embedded symbol definitions and writes only the starter body at that
revision. It returns a fresh revision or a conflict; it never creates
a starter, saves shared definitions, or changes an existing page. Neither
operation grants arbitrary template access to a page editor.

`previewPageStarterRecovery(contentJson, locale[, pageIndex, tenantId])`
validates the same bounded recovery body with tenant-wide management access
and the exact locale's shared-section catalog. It returns
`{ html, pageIndex, pageCount }` for one zero-based page (the first if omitted)
without a layout, under the same inert, network-restricted policy as
`previewPageStarter`. A page index outside the blueprint fails validation;
the renderer does not switch back to the first page. It does not reserve a key, create a starter, or modify
any existing record. Static preview restrictions do not replace validation
when the operator later saves or publishes a page.

`recoverPageStarter(input[, tenantId])` imports a copied `StarterPreset`
JSON (up to 1 MiB) into a separate starter. It requires the same management
scope and validates section references against the current tenant catalog in
the selected exact locale. It removes any embedded section catalog,
rejects built-in keys, and uses an atomic create-only insert for tenant keys.
Name and category are supplied by the caller; cover and description stay
empty and the suggested layout is `default`. The source starter, templates,
shared sections and existing pages are never mutated.

## Current menu contract

- Base `menus` and `menu_items` rows contain only language-neutral identity,
  hierarchy, routing and presentation mechanics.
- Menu names and item titles exist only in tenant-composite translation rows.
- The host passes an already-resolved effective locale to `MenuService`; the
  service requires exact menu and item translations for that locale.
- Missing localized navigation fails visibly. English and arbitrary first-row
  fallback selection are not part of the Pages menu runtime.
- Every item created through the service carries exactly the locale set owned by
  its parent menu.
- GraphQL exposes `menu(id, locale)` and `createMenu(input, locale)` using the
  same exact-locale DTO contract.
- HTTP exposes `GET /api/menus/{id}` and `POST /api/admin/menus`; request locale
  defaults to the host-resolved `RequestContext.locale`.
- Menu location is descriptive until a dedicated active-location identity is
  enforced. Adapters must not choose an arbitrary first menu by location.

## Document acknowledgement and concurrency

`PageService::save_document`, `save_inline_document` and `restore_body_revision` compare the observed
working-copy token in the Pages write transaction, generate a microsecond revision
strictly newer than the current stored revision, append the body journal, and
build their `PageResponse` inside the same transaction (including site symbols).
The accepted write cannot be acknowledged with a subsequent writer's revision.

Callers may use `PageService::save_document_with_receipt` and supply an ASCII
idempotency key (1..128 characters from `A-Za-z0-9-_.:`). Pages binds it to the
actor and a hash of the normalized, layout-stripped command. An exact repeat
returns the **original** response, even after later saves; different content
or actor with the same key fails with
`PAGE_DOCUMENT_SAVE_IDEMPOTENCY_CONFLICT`. The read-only
`PageService::document_save_receipt` and GraphQL
`pageDocumentSaveReceipt(id, idempotencyKey, tenantId)` return a stored
acknowledgement with current write authorization checked, without re-executing.
Missing receipts do not establish failure for an in-flight request.
The latest 64 full responses per page are replayable; older hash/key
tombstones produce `PAGE_DOCUMENT_SAVE_RECEIPT_EXPIRED` instead of replaying
or re-executing an uncertain operation.

The GraphQL `SaveGqlPageDocumentInput.idempotencyKey` is optional, preserving
legacy CAS-only clients. The Leptos SSR Fly adapter derives a stable key from
tenant, actor, page, expected revision, locale and canonical project.
See the [save receipts ADR](../../../DECISIONS/2026-11-23-page-document-save-receipts.md).
Restore/lifecycle commands do not yet have this save receipt contract.
PostgreSQL/MySQL use the page lock; SQLite may return busy/locked errors.
The new migration supports PostgreSQL/SQLite, not MySQL. The SSR Page Builder
adapter performs one receipt query after ambiguous network/HTTP 408, 429 or 5xx
save errors and accepts only a stored acknowledgement for that request. When
the receipt is absent or cannot be read, it returns stable
`PAGE_DOCUMENT_SAVE_OUTCOME_UNKNOWN` and preserves the unsaved draft; this
maps to an application-level 503 problem, not a 422 validation rejection.
GraphQL/auth/ordinary HTTP 4xx failures are never silently reconciled. The
query is not an automatic retry or proof of a failed operation. Independent
SQLite-connection and opt-in PostgreSQL race tests are authored, but remain
unexecuted; production release sign-off is pending.

## Events

The host-selected `TransactionalEventBus` publishes page lifecycle changes in the
same transaction. Search reloads the affected page ID and supports an explicit
rebuild. Working-copy saves, restores and unpublished metadata edits stay in
Pages. The public artifact cache is scoped to the current binding version.

## Domain invariants

- Tenant/resource isolation and effective permission checks are mandatory.
- Slugs are unique per tenant and locale.
- Writes use optimistic page versions.
- Builder feature gates fail with typed errors.
- Metadata-only changes must not replace an existing page body.
- Publishing a Fly document validates readiness, compiles a deterministic
  artifact and binds it before the published state becomes visible.
- `publish_reviewed` decides everything on data read under its transaction's
  locks, in the order recorded in
  `rustok-page-builder/contracts/page-builder-publish-runtime-review.json`
  (`new_operation_order`). The scenario gate and the compilation may be computed
  before the transaction; the transaction uses that result only when the
  expanded documents and the promoted baseline it read under its locks are the
  ones the result was computed from, and otherwise runs both steps itself.
- Missing providers or invalid projects fail visibly; no fallback model is
  synthesized. Starter instantiation propagates Fly's ambiguous-identity remap failure as a
  Pages validation error.

## Adapter obligations

Changes to public DTO fields require synchronized GraphQL, HTTP, admin and
storefront updates. Error classes for validation, authorization, conflict,
feature-disabled, integrity and not-found outcomes must retain their semantics.

## Minimum Contract Set

### Input DTOs/Commands

- `CreatePageInput`, `UpdatePageInput`, `PageTranslationInput`, `PageBodyInput`: Control core page attributes and visual document bindings.
- `CreateMenuInput`, `UpdateMenuInput`, `MenuItemInput`: Manage localized menu hierarchy.
- `ImportPageRouteHistoryInput`, `AuditPageArtifactsInput`: Manage routing history and artifact integrity.

### Domain Invariants

- Tenant isolation and permission enforcement are non-negotiable across all mutations.
- Unique slug constraints per tenant and locale prevent routing collisions.
- Published state requires pre-compiled, validated deterministic landing artifacts.

### Events / Outbox Side Effects

- Page creation, public metadata updates, publication transitions, rollbacks and deletion publish domain events via `TransactionalEventBus`.
- Event payloads adhere to platform-wide JSON schema invariants.

### Errors / Failure Codes

- `PagesError` variants: `Validation`, `NotFound`, `Forbidden`, `Conflict`, `Database`, `Internal`.
- Typed error codes (e.g. `CANNOT_DELETE_PUBLISHED_ERROR_CODE`) are mapped to consistent client status codes.

## SSR browser operation receipt contract

The Pages SSR Fly browser-intent envelope accepts optional `operation_id`.
Strict editable SSR hosts create an owner-bound draft session before rendering
and require a session token/generation for each mutating operation. The server
fingerprints the envelope without its operation ID and atomically stores a
bounded acknowledgement with the session generation. The same ID and
fingerprint replay the stored acknowledgement before optimistic generation
validation; a different fingerprint returns an operation-ID conflict.

The read-only `resolve_operation` intent returns either `committed` or
`unknown`. Unknown is not failure and does not trigger a mutation retry.
Clients must preserve the original request and only retry it explicitly with
the same ID. Browser storage is tab-scoped. Custom
`SsrDraftSessionStore` implementations must advertise atomic receipt support;
unsupported stores fail closed for editable SSR rendering. This contract does
not cover all direct-write clients, restore/lifecycle operations, or Dioxus
host parity.

### Direct static landing prevalidation and receipt read

Consumers may use the host-bound `PageService::validate_static_publish_source(&self, ...)`
to reject invalid standalone authored landing input before external orchestration
writes. The same selected static engine is required for preflight and reviewed
publication; missing or explicitly withdrawn bindings fail closed. The helper
calls the same static sanitizer but is not a reviewed publication,
runtime materialization, or artifact receipt. The publish command repeats every
authoritative gate. `PageService::current_reviewed_publish_receipt` reads a
tenant/page-scoped idempotency receipt under publish authorization and checks
the current published version and timestamp. It grants no mutation authority,
does not authorize a follow-up Channel assignment, and returns false for an
unrelated draft or superseded publication.


### Forum starter heading contract

Forum starters publish an editable static H1 along with the existing empty
route-bound Forum slots. The category and topic variants tag their fallback H1
with `data-rustok-forum-heading-fallback` and the matching surface kind. The
Forum owner supplies its live localized H1 when that route resolves. Both
storefront hosts hide only the matching fallback while that live heading
exists. The index title and standalone/static pages retain the authored H1;
no generic publication readiness rule or artifact content is relaxed.
