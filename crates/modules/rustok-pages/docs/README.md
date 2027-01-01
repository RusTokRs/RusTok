# `rustok-pages` Documentation

`rustok-pages` is the domain module for Pages metadata, current Fly documents,
channel visibility and deterministic published artifacts.

## Translation change ordering

The Pages translation journal uses tenant-local commit positions for both
inventory and coverage. PostgreSQL assigns them at commit and SQLite
serializes writers. The migration backfills retained history. A legacy UUID
checkpoint replays that history instead of resuming from a potentially
skipped commit. Apply `m20261208_000239_order_pages_translation_changes` and
drain old inventory readers before persisting versioned checkpoints.

## Purpose

- publish the canonical Pages runtime contract;
- keep persistence, transport adapters and UI packages module-owned;
- provide one current visual-document model without fallback editors or block
  storage;
- remain tenant- and channel-aware without reverting to shared node storage.

## Scope

- `PageService`, `PageBuilderArtifactService` and
  `PageBuilderScenarioBaselineService`;
- storage for pages, translations, bodies, channel visibility, scenario
  baselines and immutable landing artifacts;
- language-agnostic base rows with normalized `VARCHAR(32)` parallel locale records,
  tenant-composite ownership and one effective locale per response;
- exact `pages/page_metadata` Translation provider snapshots and owner-local
  application for title, review-only slug, meta title and meta description;
- per-locale revisions and a content-free owner change journal; Translation
  never receives direct Pages table-write access;
- GraphQL/REST adapters and Leptos admin/storefront packages;
- canonical Fly writes carry one typed `document` field and select the Page
  Builder format server-side; callers do not submit a body format or a parallel
  serialized-content field;
- deterministic publish/build/integrity and storefront artifact delivery;
- typed permission, feature-gate, revision and artifact-integrity failures;
- optional, immutable document-operation identities for save and restore,
  with explicit recovery of committed acknowledgements, as specified by
  [the Pages save receipt ADR](../../../../DECISIONS/2026-11-23-page-document-save-receipts.md);
- durable page-create and lifecycle-operation receipts for create (including an
  initial document), unpublish, archive and delete, as specified by
  [the create/lifecycle receipt ADR](../../../../DECISIONS/2026-11-24-page-create-and-lifecycle-operation-receipts.md).

## Current-only rules

- `pages[].component` is the component-tree authority.
- `page_blocks`, `PageBlock`, `BlockService` and block mutations are removed.
- The old Next/GrapesJS editor and parallel JSON/CRUD editor are not supported.
- Page Builder supplies capability contracts and Fly runtime primitives; Pages
  owns metadata, persistence, lifecycle, routing and artifact selection.
- Missing providers and invalid documents fail visibly rather than falling back
  to another document model.
- The page body is authoring state: reads return it only to a principal that may
  save or publish the document. Storefronts render the published landing (`landing` in
  GraphQL, the bound artifact in the native adapter) and have no fallback
  content source. A published page without a landing has no storefront route.
- Every page read says whether the body was withheld: `document_readable`
  (`documentReadable` in GraphQL) is `false` when the principal may not read the
  document, and `true` with an absent body when the page has no document in the
  effective locale. Write commands answer with the caller's read, so the same
  rule applies to their responses. The Leptos admin opens the editor only when
  the field is `true`.
- Channel-scoped public SEO delivery uses the exact host-selected neutral
  publication proof, shared with mounted Pages. Metadata, canonical locale
  and bound alternates cannot escape the enabled language directory; public
  SEO text/image does not borrow a landing artifact in a different locale.
  Authoring retains independent translation inventory. Persisted sitemap
  generation is a separate channel-scoping cutover.
- SEO target, bulk, and sitemap reads project metadata without loading editor
  documents, drafts, or the site symbol catalog. Bulk and sitemap batches resolve
  metadata in one owner snapshot rather than re-reading each page. The fallback
  description and primary image still come from the current published landing.
- The search document of a page carries the text of the landing bound to the
  page locale. A published page without a bound landing has no search document
  and no sitemap entry. The sitemap prefers the tenant default and platform
  languages, then checks the other translations in locale order. Its primary
  URL and image describe the same bound translation. Both public SEO and
  sitemap alternate links require an exact published landing for that language;
  a route that can only fall back to another language is not advertised as a
  translation. Public SEO does not invent a route when the storefront locale
  chain finds no translation. The SEO editor and bulk tools may then show the
  first available translation in locale order, with that translation's own URL.
- The revision journal of a document is readable under the document read rule
  (`pages:update` or `pages:publish` over the page); restoring a revision
  requires `pages:update`.
- Document save and revision restore commit authoring state, history and the
  operation receipt within Pages. Public cache and Search updates depend on
  public page changes.
- Receipt-backed create/lifecycle retries replay the original committed
  acknowledgement before slug/CAS/page-existence checks. Delete receipts are
  independent of the page row and survive deletion; clients must reuse the
  original key only for the same operation and payload.
- An unpublished page exists only for principals that hold a page authoring
  permission; any other principal is a visitor of the request channel, on
  GraphQL and on REST.
- Operator homepage assignments and Web routing commands use the independent
  selected Channel write port. Pages owns current actor/policy and fresh
  publication/locale admission; observation of an exact completed receipt
  precedes live publication checks. Channel owns CAS, atomic receipt and
  profile/side-effect commit. Updated admin clients retain caller UUIDs until
  matching success; legacy inputs without a key are one-shot compatibility.
- Public GraphQL, REST and native storefront admission use the host-selected
  `ActiveChannelSelectionPort` from `rustok-channel-ports`. A scoped request
  never falls back to Channel storage when its provider is absent. Authoring
  permissions and Channel-owned homepage assignment management are unchanged.
- An unscoped tenant explicitly confirmed to have no Channel rows may resolve
  its legacy home or section assignment through the selected Modules
  `SharedStaticModuleSettingsReader`; explicit withdrawal or read failure is
  not an absent settings record. The admitted Web workspace reads global
  Channel URL defaults via the same selected contract. Neither path reads
  Tenant runtime storage.
- Homepage workspace language admission reads the exact selected Channel
  `SharedChannelLocalePolicyPort` with a bounded deadline. The Pages
  operator verifies project and Channel ID, the active state, and revisioned
  locale policy; the page-options query also verifies the matching slug.
  Fresh assignment and Web routing forward the exact observed locale
  revision and directory. The Channel owner revalidates them under its
  profile CAS lock before mutation. Completed receipts preserve the exact
  original result even if the language policy changed. Public section routes
  retain request locale admission.
- Pages checks current publication and channel visibility and resolves a
  locale binding before using the versioned artifact cache. GraphQL, REST and
  the native storefront share the immutable artifact entry. The native list
  reads current Pages membership from the owner. Each list response reads its
  total, rows, resolved translations and channels from one database snapshot.
  The public GraphQL list uses an explicit locale filter or the negotiated
  request locale before falling back to the tenant default, matching the
  native storefront's locale precedence.
  Each SEO scan batch is likewise consistent; a later page or batch starts a
  fresh snapshot. Reads by ID likewise keep metadata and the authorized working
  copy in one snapshot. Reads by slug rank visible published translations and
  load the selected page from that same snapshot. Artifact delivery still checks
  the current binding independently. See the [owner-local operations
  ADR](../../../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md#pages-and-taxonomy-search).

## Known Limitations

Pages owns an exact-locale, revision-guarded layout catalog. Non-default layouts
compose their header and footer symbols into the page body for builder preview,
review and reviewed publish; published artifacts remain immutable. The Leptos
admin's interactive layout form arranges named catalog symbols above and below
a fixed page-content slot, with keyboard-accessible move and remove controls.
That form edits slot order and membership. To edit a reusable definition,
the hydrated Site Symbols catalog opens it as one Fly section with an isolated
preview. Save projects only the section's components, styles and assets back
to the existing revision-checked symbol mutation; nested sections stay
references. The standalone SSR workbench also has a native plain-text and heading editor
with multiline input. Its preview button opens the unsaved text in a separate,
sandboxed tab without writing to the catalog or clearing the form. Both
preview and save check the exact-locale symbol revision; neither republishes
pages. Line breaks round-trip without changing the layer’s Fly styles. It applies the same Fly patch to the selected
saved definition and sends the observed revision to the same Pages write
command without requiring hydration. Block and style editing still use the
hydrated editor.
The standalone admin can open an unsaved slot arrangement as a read-only
preview document with a fixed sample body. It resolves exact-locale symbols
under `pages:manage` and uses the existing preview response policy with form
submission disabled. Preview neither saves the layout nor republishes pages.
The standalone SSR editor creates and arranges layouts without JavaScript.
Add, remove and reorder operate on the submitted draft only. Explicit create
never replaces an existing layout; editing checks the observed revision.
Both editors can reuse an unsaved arrangement as a new layout, even when the
source changed or was removed. The operator must choose a new key in the same
locale and explicitly create it; neither source layouts nor page assignments
are changed. The owner returns `PAGE_LAYOUT_REVISION_CONFLICT` for saves that
fail the create-only or revision precondition. These writes validate the
exact-locale symbol references and do not republish pages. Layout arrangement
is owned by the Rust admin; the classic Next admin exposes page and starter
management, not shared layout arrangement. The native
editor can also delete a saved layout after confirmation, without reassigning
pages. The owner rejects deletion while any page carries the key, regardless
of publication status or locale. Layout mutations compare opaque UUID
revisions that change on every write and are never reset by reusing a key.
Apply the catalog revision migration during a maintenance window and deploy
the server and matching admin together; old editor forms must reload. A full Fly template
canvas remains open. Authenticated
`pages:create` principals can list usable exact-locale layout keys; without
`pages:manage` only virtual `default` is returned. Full catalog definitions,
arbitrary layout previews and catalog changes remain `pages:manage`-only.
The builder preview of an existing page takes only its page ID, exact document
locale and transient body; Pages rechecks source authority and resolves the
assigned layout itself in a read snapshot. Saved previews still read their body
from storage. Neither preview writes the working copy or published artifact. Both create
forms check the chosen key against the catalog and recheck immediately before
creation, failing visibly on lookup errors. REST and GraphQL creation
and page duplication require a real exact-locale layout for every assigned
locale, or the virtual default. Non-default selection is serialized with
catalog deletion on PostgreSQL and SQLite without pinning a specific
layout revision. SQLite contention can return a busy error. This does
not rewrite existing legacy labels. Deploy the changed GraphQL schema
and both admins together; old successful create receipts remain
replayable without admitting new unchecked writes. Reviewed publish
still resolves non-default layouts for every published body locale.

See the [page layout decision](../../../../DECISIONS/2026-10-09-page-layouts-and-menu-page-links.md).
Layout and site-symbol edits still require manual review and republication.
Direct symbol writes compare the opaque `revision` returned by `siteSymbols`
or `siteSymbol` for the exact tenant, locale and case-sensitive ID. Omit
`expectedRevision` on `saveSiteSymbol` only for creation; edits and
`deleteSiteSymbol` require the observed revision. A stale write reports
`PAGE_SITE_SYMBOL_REVISION_CONFLICT` instead of overwriting or deleting the
current definition. A null display name also removes the old name from the
Fly definition. Pages checks the precondition and dependencies under the
catalog writer lock; existing published artifacts and the page-body catalog
revision contract are unchanged. This API cutover requires deploying the
server and its admin client together.
The Leptos Pages admin has a native GET report linked from each custom layout
(`pageTemplatePublishedUsage`, `pages:manage`). It pages through currently
assigned pages with a published landing in the exact requested locale and
links to their corresponding editor. It neither publishes nor claims any
listed landing is stale.
A separate manage-only GraphQL report, `pageTemplateDeletionBlockers`, uses the
same tenant and exact-key assignment predicate as deletion: it includes
unpublished and archived pages and does not filter by translation locale
or channel. The requested locale only chooses which translation to display.
The result is a current read-only view, not a deletion precondition or a
publication freshness signal.


Document, create and lifecycle receipt migrations target PostgreSQL in
production and SQLite in integration tests. GraphQL idempotency keys are optional for
legacy callers, but the Next admin always supplies them for create/unpublish/
delete and sends the observed page version for unpublish/delete. Create and
lifecycle receipts intentionally have no page foreign key so their acknowledgements
survive deletion. Their response snapshots/tombstones currently have no compaction
policy; volume is expected to be low, but retention monitoring remains open.


Page starters are separate from layouts. The backend catalog combines built-ins
and tenant records, with tenant keys overriding built-ins before category
filtering. Save rejects documents that cannot be cloned, and instantiation
reissues identities. Both admin create forms select from that server catalog and
request instantiation at the observed revision and page locale; template text is not rewritten
with the page title. Embedded site-symbol catalogs are never imported as authority:
linked starters use the current exact-locale catalog and require `pages:manage`,
while unlinked starters discard embedded definitions. Missing references and stale
catalog revisions fail instead of replacing current site symbols. Both admin UIs can
create a new starter from a page's saved exact-locale working body, explicitly excluding
unsaved editor changes. The returned state and revision identify the captured body;
source selection and insertion are not revision-locked as one transaction. This flow
cannot replace existing or built-in keys. Both admin UIs also provide tenant-only
metadata editing and confirmed deletion with observed revision tokens; metadata
updates leave the document and thumbnail untouched. Built-ins are read-only and
deleting an override reveals its built-in. Both interactive catalogs can copy
an observed tenant or built-in starter into a new tenant key. Copying saves the
same document and suggested layout, without creating a page or changing the
source; a stale selection or an occupied destination is rejected.
In both interactive create forms (Leptos and classic Next), **Preview starter**
renders the exact selected saved revision for the requested locale, without
creating a page. Only the body is shown, without shared layout or externally
hosted media. The preview is read-only and sandboxed.
**Use suggested layout** selects the suggested key only if the
current exact-locale catalog lists it. This is an explicit choice, not a side effect
of selecting a starter. The chosen key still passes the normal server-side layout
validation path. Tenant starter saves and deletes use opaque revision tokens.
`default_template_key` is syntax-checked when saved, not resolved for a locale.
Old writers must be stopped during the CAS migration.

## Integration

The Next Admin page and starter catalog use the same-origin GraphQL gateway.
The current Auth owner permission snapshot controls visibility of starter
management. The Pages owner checks authorization again on each write.

- Pages owns its public `PageStatus` lifecycle value. Shared locale selection comes directly from `rustok-api`, with no Content runtime import.
- `rustok-page-builder` supplies FBA capability and rollout contracts.
- `fly` supplies current document validation and deterministic rendering.
- `rustok-channel` supplies module-level channel gating; Pages owns page-level
  visibility.
- `rustok-navigation` owns menus and menu-item localization; Pages may compose
  Navigation public contracts without owning its storage.
- host applications connect module UI through generated manifest composition.

## Route query boundedness

Route resolution and immutable route-history recording batch tenant-scoped reads. The current published-route resolver uses one candidate-translation query plus one published-page `IN` query; publication snapshots and delete tombstones preload their existing route rows before per-row decision logic. Historical route semantics remain fail-closed on duplicate or conflicting rows.

## Verification

- `cargo xtask module validate pages`
- `cargo xtask module test pages`
- `cargo test -p rustok-pages`
- `cargo test -p rustok-pages-admin`
- `cargo test -p rustok-pages-storefront`
- `npm run verify:page-builder:consumer:pages`
- `npm run verify:page-builder:fba:baseline`
- Pages no-legacy/no-block source guardrails

## Related documents

- [Crate README](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Admin package](../admin/README.md)
- [Storefront package](../storefront/README.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)
- [Pages document save receipt ADR](../../../../DECISIONS/2026-11-23-page-document-save-receipts.md)
- [Pages create/lifecycle receipt ADR](../../../../DECISIONS/2026-11-24-page-create-and-lifecycle-operation-receipts.md)

### Immutable Artifact Integrity & Repair Specifications

- [Artifact Repair Rollback Continuity](./artifact-repair-rollback-continuity.md)
- [Explicit Artifact Repair Transports](./explicit-artifact-repair-transports.md)
- [Explicit Immutable Artifact Binding Replacement](./explicit-immutable-artifact-binding-replacement.md)
- [Explicit Immutable Artifact Loss Activation Recovery](./explicit-immutable-artifact-loss-activation-recovery.md)
- [Explicit Immutable Artifact Rebuild](./explicit-immutable-artifact-rebuild.md)
- [Immutable Artifact Integrity Audit Transport](./immutable-artifact-integrity-audit-transport.md)
- [Immutable Artifact Integrity Audit](./immutable-artifact-integrity-audit.md)
- [Immutable Artifact Rebuild Provenance](./immutable-artifact-rebuild-provenance.md)

### Concurrent Page Builder settings changes

PostgreSQL Page Builder mutations use READ COMMITTED and share the Modules
owner's existing slug gate before reading tenant settings. This covers an
absent override row as well as an existing one. If a settings writer holds
the gate, the mutation returns the retryable conflict
`PAGE_MODULE_SETTINGS_BUSY`; retry the whole command with its original
idempotency key. A settled receipt can still be replayed without re-admitting
a write. SQLite continues to use its existing immediate transaction.
The SQLite read now resolves both native and text-backed tenant UUIDs; an
explicit Builder disable remains visible regardless of the stored UUID format.
Duplicate overrides for the same logical tenant/module fail instead of using
defaults.

Mounted public Pages readers use the host-admitted exact Channel publication
language snapshot for metadata, list pagination, routes and immutable
landing bindings. Disabled locales cannot enter the delivery fallback chain
or be recovered from cached HTML. See [public delivery language selection](implementation-plan.md#channel-owned-public-delivery-language-selection-2027-01-01).
