# rustok-product-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-product` module.

For full public interface and contract definitions, see [CRATE_API.md](CRATE_API.md).

## Category image admin contract

Product category image reads and writes dispatch through one admitted Product
use case. Commerce GraphQL exposes `productCategoryImage` and
`setProductCategoryImage`; the native admin server functions use
`product/admin/category-image` and `product/admin/set-category-image`.
The selected embedded Product and Taxonomy owners admit only a live structural
category in the authenticated tenant. Assigning an image also requires the
effective Media module, Media read permission, and a deliverable public image.
A clear must be explicit: GraphQL passes `imageMediaId: null`; native uses
`clear`. Revisions are decimal strings across transports. On a stale revision
the editor must reload, not retry with the latest revision automatically.
The routed Categories workspace embeds the Media-owned public image picker for
an admitted structural category. A selected file or removal remains a local
draft until **Save**. Failed or stale saves never update the stored selection.
The editor previews the confirmed or staged selection from the Media owner’s
exact, tenant-scoped asset read. If the image cannot be previewed, the editor
reports that separately from the assignment; an unavailable preview never
changes the saved reference or its revision. Changing authenticated scope or
category discards the local draft and any late response. The picker does not
upload a new file or write Product media attachments.

## Responsibilities

- Exposes the product catalog admin root view used by `apps/admin`.
- Keeps product list/create/edit/publish/archive workflow inside the product-owned package.
- Keeps admin shell copy, profile-panel state, list/status/filter, list-card view-model, editor shell view-model, shipping-profile, selected-summary, pricing-preview and pricing deep-link presentation helpers in framework-agnostic `src/core.rs`, leaving Leptos as the render/effect adapter.
- The mounted `ui::ProductAdmin` in `src/ui/mod.rs` renders the page selected by `src/core/route.rs`. `src/ui/product_grid.rs`, `src/ui/product_editor.rs`, `src/ui/attributes.rs` and `src/ui/categories.rs` own those pages. `src/ui/leptos.rs` owns the shared sections those pages mount, including typed attribute values, variant axes and category-schema authoring.
- Routes admin data operations through `src/transport.rs`, with GraphQL operations in `src/transport/graphql_adapter.rs` and native server functions in `src/transport/native_server_adapter.rs`.
- The routed Product editor supplies Variant mutation requests to the durable
  write journal. The Media panel receives the loaded bootstrap model through
  the transport facade.
- Builds native catalog schema services from `HostRuntimeContext` DB and typed `TransactionalEventBus` host handles without a package-local framework runtime or framework-specific outbox adapter.
- Participates in manifest-driven admin composition through `rustok-module.toml`.
- Uses registry-backed shipping-profile selection so catalog operators work with typed product bindings instead of raw slug text.
- Bundle composition, discounts and component inventory rules are owned by the optional
  `rustok-product-bundles` module and are configured at `/admin/bundles`; the Product editor
  does not collect unsaved bundle fields.
- Digital fulfillment has no owning module yet. Existing digital products remain readable/editable
  as catalog records, but new digital-product creation is blocked and no file/download settings
  are presented as if they were persisted.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]`.
- Embeds owner-side product SEO editing through `rustok-seo-panel` so product metadata stays inside the product screen.

## Entry Points

- `ProductAdmin` - mounted root admin view re-exported from `ui` and rendered from the host admin registry.
- `ProductGridPage`, `ProductEditorPage`, `AttributesPage`, `CategoriesPage` - routed pages of the mounted surface.
- `core::*` helpers for product admin shell copy, profile-panel state, product list/status/filter labels, list-card view-models, editor shell view-models, selected-summary view-models, pricing previews and pricing deep links.
- `transport::*` facade functions for product admin native and GraphQL operations.

### Non-mounted reference compositions

Crate-private `ui::leptos::ProductAdmin` and `ui::catalog_admin::ProductAdmin` (the same composition behind
the catalog-controls query shell) are **not mounted**: the host code generator mounts
`ui::ProductAdmin`. They remain the catalog-controls reference pinned by the catalog
verification suite, not alternate advertised entry points. A selected `product_id` now mounts
the same keyed `ProductEditorPage` as the routed surface, independently of Product GET. The
unselected catalog/create reference does not duplicate the saved-document recovery boundary.
Existing Variant rows are edited in the routed editor with its mutation journal.
Every capability they expose is reachable on the mounted surface: list controls and search in `ui/product_grid.rs` + `ui/catalog_admin.rs`, editor shell and media in `ui/product_editor.rs`, typed attribute values through `ProductAttributeValuesSection`, variant axes through `ProductVariantAxesSection`, standalone SKU creation/recovery through `ProductVariantCreateSection` and existing-row editing through `ProductVariantsPanel`, attribute/schema authoring in `ui/attributes.rs`, and category work in `ui/categories.rs`. New feature work belongs on the mounted pages and the shared sections; the reference compositions must not grow independent write workflows.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Uses the `rustok-commerce` GraphQL contract for product CRUD while ownership moves to module-owned UI.
- Treats `product -> variants.prices` as a catalog compatibility snapshot and now
  renders pricing-authoritative preview through a separate `adminPricingProduct`
  hook instead of presenting catalog snapshot rows as resolved prices.
- Links directly into `rustok-pricing/admin` with prefilled product id and
  pricing context so operators can move from catalog editing to pricing control
  without reselecting the product.
- Uses the shared `rustok-seo` GraphQL contract through `rustok-seo-panel`
  for explicit product SEO authoring.
- Accepts Product deep links through typed `product_id`, and dictionary selection through
  `attribute_id` plus optional `option_id`, without generic `id`/display-field aliases.
- Reads the effective UI locale from `UiRouteContext.locale`; product translation edits and edit-form hydration both resolve against that host-owned locale without a package-local locale override.

## Admin catalog pagination

The mounted `ProductGridPage` uses the Product owner's page metadata rather than slicing a fixed
client-side array. The requested `page` and `per_page` travel through the profile-selected
transport (native server functions for SSR/hydrate, GraphQL for CSR); both paths return the same
`items/total/page/per_page/has_next` contract. The grid runs in server-pagination mode, writes
page changes back to the route query, clamps stale deep links to the last available page, and
accumulates fetched pages only when infinite-scroll mode is selected. Facet counts intentionally
remain unpaginated.

Title, status and vendor filters are stored in the route and executed by the
owner before pagination. The same filter set drives the facet counts. Vendor
matching is exact in native and GraphQL catalog reads.

## Documentation

- See [platform docs](../../../../docs/index.md).

## Editorial save boundary

The mounted editor binds `ProductAttributeValuesSection` to its candidate category and shared
`ProductDraft`; typed fields are available before creation. Saving the Product composes its
localized value batches and status in the same owner transaction. There is no second EAV or status
save. Detached cleanup remains an explicit independent command. Value re-fetches preserve dirty
fields; only acknowledged catalog saves clear their dirty state. The older unkeyed lifecycle
GraphQL implementation has been removed; `product_lifecycle_graphql` is the sole lifecycle gateway.

Existing Variant edits are an explicit **independent action**, not a second command hidden behind
Product Save/Publish. The pricing card identifies the exact Variant hydrated into its controls and
provides `Save only this variant`; ordinary document Save respects the selected status. Each
acknowledgement updates only its confirmed local snapshot without a whole-editor refetch that
would overwrite the other block's unsaved fields. Inputs are disabled while either of these commands runs.

The compact `ProductVariantsPanel` row editor also targets the exact selected Variant snapshot.
Its sparse update omits unchanged Inventory/Pricing state, uses that Variant's own primary currency,
and preserves its compare-at and secondary-currency prices. Missing SKU/price values stay empty;
display placeholders are never submitted as business data.

Variant controls are snapshotted before bootstrap/IO. Empty base-price input leaves prices alone,
not an implicit free USD row; removing the primary-currency price requires the explicit Clear action.
Zero and decimal precision remain valid. Invalid local scalars are refused before sending;
SKU/barcode/shipping-profile clears remain explicit nullable patches, while untouched fields stay
Keep. Full nullable Variant form coverage remains a separate gap. Existing-row Variant update
and delete now persist their exact request, expected revision and caller key in a per-Product
session journal; reload recovery replays only that immutable snapshot. This is source wiring,
not mounted-runtime certification. Source regression tests are authored but unrun without Cargo/rustc. Source guards are not compilation, database or mounted-client evidence. Whole-screen multi-command
atomicity is not claimed: Product document/category/EAV/publication remains the atomic Save scope.


## Admin catalog trusted context (2026-10-18)

Native list and facet reads now propagate canonical RequestContext rejection before owner
queries, even with an explicit locale. Existing authentication, permission and tenant checks
remain mandatory. Successful locale precedence and owner translation fallback are unchanged.
See the [current contract](../docs/product-public-error-diagnostic-safety.md#admin-catalog-context-admission-continuation-2026-10-18).
This is source-only/unintegrated: two new source scenarios are unrun; compilation, host trusted
resolved-locale composition, and mounted profile behavior remain maintainer verification gates.


## Known Limitations / Pending Implementation

Variant-axis policy authoring and atomic sparse Product creation are implemented in source,
including the mounted `ui/product_editor.rs` path. The first untouched category draft seeds
required/default axes; subsequent category/value edits preserve rows and require explicit
correction. `core/initial_catalog.rs` owns selection/assignment/scalar validation, and
`ui/initial_variants.rs` uses the canonical `rustok-ui-leptos` controls. The existing Product create
command receives the exact selected axes/SKUs, not a temporary default SKU followed by writes.

Standalone SKU creation/recovery is mounted through `ProductVariantCreateSection` outside the
document fieldset. `ProductVariantsPanel` edits and can retire an existing SKU only when
another variant remains; deletion requires explicit confirmation and the current variant revision.
The Product owner performs Inventory/Pricing cleanup in the same transaction and refuses
retirement while stock, reservations or historical Inventory references remain. Projection refresh
only merges acknowledged variants/axes; it does not rebase dirty document controls, and it moves
the separate SKU editor to a surviving variant only when its exact target was retired. Persisted-axis
writes are blocked while the category is dirty. The mounted Product document and the
specialized editor sections and mounted grid status/deletion actions now use per-tab
durable browser journals. Confirmed Product changes also emit same-origin peer-write
notices shared with Next.js; the unmounted catalog reference retains memory-only helpers.

`core/variant_axes.rs`, `ui/variant_axes.rs` and the selected native/GraphQL adapters now own
existing-axis preview/full-tuple correction/CAS in source. Localized recovery controls persist
an immutable axes request/key/locale under sessionStorage plus a stable URL marker; unknown
outcomes never fall back to another transport/provider. Recovery remains reachable outside the
locked document fieldset even when Product loading fails. Metadata refresh preserves selections;
oversized dictionaries retain saved selections only and explicitly refuse new-axis authoring.
A terminal axes receipt does not rebase dirty document fields or supply a new Product revision.
See the [owner workflow/recovery contract](../docs/variant-axis-reconfiguration.md).

`core/combinations.rs` and `ui/combinations.rs` now implement bounded candidate browsing and
explicit picking on both mounted create/standalone-SKU forms, matching the Next package's
local projection. Filters do not alter canonical axes; saved membership must be complete and
at most 256 SKUs, matching the Product owner's shared creation, reconfiguration, read and deletion
ceiling; candidate spaces are at most 4096, pages 12 rows. Invalid source/stale filters refuse
visibly. Initial picks add only one unpriced draft, or fill the existing manual tuple
without adding a row; saved picks replace only tuple fields. The ordinary owner commands remain
the writers. SKU grids show actual named assignments, missing assignments and a localized default
tuple rather than using an opaque combination encoding as display text. See the
[workflow and release gates](../docs/variant-combinations.md).

Standalone creation now shares `core/write_journal.rs` and `transport/write_journal.rs` with
axes, preserving the axes persisted shape. It freezes full input/key/locale/scope before IO,
retains the terminal draft for explicit correction, and replays without a Product GET. Native
SSR/hydrate JSON ingress uses the authenticated host-selected command port; GraphQL preserves
owner metadata. Neither switches provider after failure. Root fresh admission verifies both
journals. Stale bootstrap/owner responses cannot change a new authenticated recovery context.
See [standalone semantics and unexecuted gates](../docs/variant-axis-reconfiguration.md#standalone-sku-creation-and-recovery).

This continuation has no Rust compilation or mounted execution evidence and no tests were run.
Axes, standalone SKU creation, existing-row Variant update/delete, dictionary definition
lifecycle, Media and the mounted Product document have durable Leptos browser recovery
in source, as do mounted grid status/delete batches; reference CRUD helpers remain memory-only.
Product create/update and remaining CRUD still use
`transport/product_lifecycle_graphql.rs`; this is not a general native CRUD cutover. Unsubmitted
local drafts/filters are not durable pending commands. Localization of other initial/schema
controls, storefront work and runtime verification remain in the
[Product plan](../docs/implementation-plan.md#variant-axis-continuation-2026-10-29).


## Attribute and option definition recovery

The mounted `ui/attributes.rs` page includes `ui/attribute_lifecycle.rs`. Its pure
`core/attribute_lifecycle.rs` and neutral DTOs prepare presentation-only updates/archive/restore;
selected native/GraphQL adapters use the installed schema ports and the existing receipt ledger,
never a direct-service fallback after failure. UUIDs/codes/storage shape and SKU/EAV links remain
stable. Archive rechecks bounded current references, including child IDs when archiving a parent;
incomplete inspection is a refusal, not evidence that a definition is unused.

The existing journal is specialized by an attribute scope and `attribute_recovery` URL marker,
without replacing Product/SKU envelopes. Full request/key/original locale precede IO; Unknown
permits exact replay even when GET fails. Missing selected UUIDs stay visible/uneditable. Fresh
requires terminal proof and publishes the original nullable target before committing Ready, so
failed full navigation cannot select the parent/another option on reload. Raw duplicate, orphan,
noncanonical, sentinel and changed URL identities fail admission. Both admin clients expose the
same owner decisions; saved owner impact outranks advisory reads.

[ADR §10c](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10c-attribute-and-option-definition-lifecycle)
and [API](CRATE_API.md#attributeoption-definition-lifecycle) specify bounds and exact-copy semantics.
Regression sources are written but unrun; this is not Rust/macro/SQL/mounted-client certification
or a general durable CRUD/storefront cutover.

## Mounted catalog URL state and stale fetch safety (2026-11-23; source only)

The mounted `ProductGridPage` derives its admin catalog filters and pagination
from `leptos-ui-routing` reactive query signals rather than a static
`UiRouteContext` snapshot. Both the owner list and facet requests read the
same route-driven selection. Changing category, vendor, typed attributes,
status, search or date sort invalidates accumulated infinite rows, selected
products and the active fetch generation. Products carry the originating
filter snapshot as well as generation, preventing an earlier asynchronous
response from reapplying its pagination or list after browser history
navigation. The GET controls preserve an existing server-side search/status
deep link. None of these changes has been built or run; the maintainer owns
runtime SSR/hydration and browser history verification.

## Server-owned catalog column filters (2026-11-23; source only)

The mounted Leptos grid is server-paginated. Its title, status and vendor column
filters now serialize into the same URL-owned `search`, `status` and `vendor`
inputs used by the Product owner, and those values are restored into the grid on
SSR, hydration and browser history navigation. The grid no longer applies a
second client-side predicate to only the currently loaded page. Product type
and creation-date column filters are intentionally not offered until the
owner's admin list contract supports those predicates; category and typed
attribute filtering remain in the catalog controls/facet panel. Vendor means
an exact Product vendor match, matching the owner and Next admin contract.
Leptos text/number filter cells invalidate their inner debounce on browser
Back/Forward, including when the restored filter value itself is unchanged.
Rust/source regression coverage is authored but not executed.

### Media asset admission (2026-12-13; source only)

Both Leptos image-add forms now share the core non-nil UUID parser. Invalid input
is rejected before transport or retry identity creation; URLs are never converted
to random asset IDs. Upload remains owned by Media. Source regression is unrun.

### Exact image alt-text editing (2026-12-13; source only)

Product detail GraphQL now requests images and their exact translation rows;
image mutations retain the same projection. The shared Media panel initializes
edits from the exact locale, omits position from alt-only changes, and forwards
an explicit empty string instead of treating it as an omitted patch. Next Admin
uses its active Product language and the same exact rows. The standalone mounted
Leptos editor mounts the same Media panel and uses the Media write recovery described below.
Tests and compilation were not executed.

### Mounted Media gallery parity (2026-12-13; source only)

The routed editor mounts the shared Media panel for attach, remove, reorder and
exact-locale alt edits. Confirmed mutations reload only images, preserving dirty
Product and SKU drafts and the document predecessor revision. The busy fence
extends through the gallery reload; on failure a refresh action is required
before another image mutation. The shared panel defaults to append, accepts an
explicit insertion position, and refuses unconfirmed Boolean write results.
Regression sources are authored, not executed.

### Durable Media caller recovery (source only)

Both Leptos Media compositions use the existing per-tab Product write journal,
scoped to tenant, actor and Product. Confirmed Media writes also emit the shared
same-origin peer notice so open Product editors can fence stale drafts. The full attach, exact-locale ALT patch,
remove or reorder request and UUID caller key are persisted before owner IO.
Unknown responses (including an unconfirmed Boolean) leave the immutable
request pending; the explicit retry uses the original locale, body and key.
Only a confirmed response or durable non-retryable owner refusal advances the
journal. Missing or changed storage with an existing URL recovery marker fails
closed. Gallery refresh remains separate from document and SKU draft hydration.
Recovery requires an authenticated bootstrap, not a successful Product GET.
The route-owned Media panel is mounted before the document fieldset; pending
retries bypass new-write admission but share the parent busy fence with Axes,
Variant creation and mutation. New document/variant/media writes fail closed
while Media recovery is unresolved or storage evidence is unavailable. The
response is fenced by its original auth generation and pending record before
browser settlement; the owner transport no longer changes browser storage after
IO. Confirmed recovery without a Product projection requests a new Product GET.
The journals remain per-tab recovery records, but every newly confirmed Product
write now emits a strict same-origin BroadcastChannel peer notice shared with
Next.js. An already-open editor for the same tenant/actor/Product fences new writes
and requires a reload to rebase. The notice contains identity metadata only; it
does not carry a request, receipt or credentials and is not a lock. Product
document writes remain protected by the owner's expected-revision compare-and-swap
if a notice is missed or BroadcastChannel is unavailable. Other origins/devices,
other actors and unjournaled owner operations are outside this advisory protocol.
Rust regressions are authored; compilation, browser and owner receipt replay
checks have not been executed.

### Media library picker (source only)

The shared Product Media panel embeds the public `rustok_media_admin::MediaImagePicker`,
using the existing Media-owned filtered search and paginated library rather than a
Product-specific Media query. A pick only fills the same validated UUID draft as
manual entry; Add image still explicitly submits through the Product durable write
journal. The picker is outside the submit form, and is disabled while the Product
Media request is busy, unresolved, or lacks its authenticated journal scope.
The Product admin crate forwards SSR/hydrate features to the Media admin UI helper,
following the Brand and Pages composition. This is a UI dependency, not a Product
backend or deployment dependency: unavailable/disabled Media or denied library reads
remain owner-reported errors; manual UUID entry remains available when Product
admission permits it. The Product owner still validates and retains the reference.
Source regression coverage is authored; Cargo, SSR/hydration, Media permission and
browser interaction checks have not been executed.

### Media recovery projection independence (source only)

The stable Media panel renders the gallery from a reactive Product projection and
remains mounted on the route ID even when the initial Product read fails. The
bootstrap is published before Product GET; older full reads cannot overwrite a
newer gallery refresh. A stale authentication generation cannot settle the
journal. Existing Axes and standalone SKU sends participate in the shared busy
fence without blocking explicit pending recovery. Product GET failures and
readback failures still require operator retry or reload. Cross-tab, grid-level
bulk mutations and other independent module surfaces are not serialized by the
editor-local fence. Compilation and runtime checks remain unexecuted.

### Durable Product document save (source only)

The routed editor persists a bounded immutable `ProductDraft` using the shared
browser journal before owner IO. The scope is tenant, actor and the exact edit
Product UUID (or the new-document slot), with the submitted locale frozen in the
request. The `document_recovery` URL marker and storage readback fail closed on
missing or changed evidence. Create, update and status changes submitted as part
of the document save use the existing Product GraphQL receipt gateway with the
persisted key and original optimistic revision. A rejected, non-retryable owner
receipt closes the attempt; all other unconfirmed outcomes preserve it. Explicit
retry is available independently of Product GET and sibling journals' readiness,
shares their busy fence and never reconstructs the body from live controls.
The original auth generation and exact pending record are checked before terminal
storage settlement. Recovery of an edit refreshes the document projection; a
confirmed create retains the returned Product UUID before navigation, and the
new route offers Open created Product or an explicit fresh intent rather than
creating a duplicate. The journal remains per-tab and does not persist unsubmitted
drafts. Confirmed writes emit a same-origin peer notice to already-open editors;
this is advisory and does not serialize in-flight writes or cross-device work.
The grid lifecycle journal below covers the mounted catalog separately; older process-local
helpers remain for the unmounted reference composition.
Source regressions are authored; compilation, tests and browser/receipt execution
remain unverified.

### Durable catalog lifecycle batches (source only)

The mounted Leptos catalog sends single and selected-row status changes/deletion
through a single tenant/actor-scoped `CatalogWriteRecord` using the shared bounded
browser journal and `catalog_recovery` query marker. Up to 256 distinct canonical
Product IDs and a separate caller UUID for each item are frozen before the first
owner request. Each confirmed or definitively rejected item is readback-persisted
before dispatching the next. An unknown reply (including delete returning false,
a mismatched status or Product ID) stops the batch; explicit resume uses only the
first pending item's original key and continues the saved suffix. Confirmed and
rejected items are never resent. Counts and rejected IDs remain visible even when
the catalog read fails or the original selection is gone. The existing owner
GraphQL status/delete contract is unchanged: the batch is not atomic and no new
optimistic revision condition is introduced for these grid commands.

An exact detached journal read fences new catalog commands against unresolved
editor document, Media, Axes and Variant writes for the selected Product, and
new editor commands against pending catalog items in the same tab. Detached reads
never authorize replay or initialize missing records. Explicit recovery of an
existing attempt does not depend on the sibling admission fence. Authentication
and exact predecessor checks run before terminal settlement; filter navigation
may reattach only a matching persisted catalog marker. Each confirmed catalog
item also emits the shared same-origin peer notice to open Leptos and Next.js
editors. This notification is advisory; it is not cross-tab mutual exclusion,
cross-client coordination or a server-side lock. The Next.js mounted grid
implements matching status/delete batch recovery, with a separate browser
storage format and same-origin Web Lock described in the Next package README.
The reference composition is not expanded.
Rust regressions and source guards are authored; compilation, tests, browser
replay and gatekeeper remain unexecuted.

### Product gallery cover

The Product editor labels the first attachment as the cover. “Set as cover”
moves an existing attachment to the front using the existing full-order write.
“Attach as the cover” inserts the new Media reference at position zero.
Both operations replay the exact saved Product write; the remaining images keep
their relative order. The catalog thumbnail and the first image on the product
page read that same persisted order.

The exact SKU editor can assign a photo from the same Product gallery. Save
only that variant to persist the attachment; choosing the Product cover clears
the assignment through the existing Variant update journal. The Product
gallery remains the media owner, and this control does not upload a new photo.
