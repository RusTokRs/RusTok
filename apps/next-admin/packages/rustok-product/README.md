# @rustok/product-admin

Module-owned Next.js administration package for the RusToK Product Catalog platform.

## Overview

This package provides the administration workspace for comprehensive product catalog management, variant matrices, category taxonomies, attribute schemas, and product bundles:

- **Products Workspace**: List, filter by status, search, and vendor; inspect and edit products with full multi-locale translations, SEO metadata, and media gallery.
- **Variants & Pricing**: Manage multi-axis product variants, SKU, barcode, inventory policy, exact major-unit decimal pricing (via `ExactDecimal` matching Rust's 96-bit decimal bounds), and explicit zero compare-at promotions.
- **Category Taxonomy**: Hierarchy of catalog categories with slugs, paths, codes, and multi-locale names. Eligible structural categories can preview the current or staged image through the Media owner, select or remove it, and save the change explicitly. An unavailable preview does not change the assignment. The persisted reference is Taxonomy-owned; a stale revision requires reloading the editor before another save.
- **Attribute Schemas**: Dynamic attribute authoring (text, integer, decimal, boolean, date, datetime, options, JSON) with filterable and sortable flags.
- **Owner integrations**: Embed the Brand directory and owner-provided Bundles and Relations controls only when each module is effectively enabled.
- **Idempotent Writes & Journaling**: Built-in write journaling (`write-journal.ts`, `write-attempt.ts`) ensuring crash-resilient write attempts, lock serialization, and recovery against network timeouts.

## Product editor write recovery (2026-11-26; source only)

Product save/status/delete/axis/variant operations and all four media mutations (add,
update, delete, reorder) share the Product write journal. Each media attempt persists
the exact request, idempotency key, tenant and actor scope before the server action runs.
An unknown result can therefore be resumed after reload with the same owner request and
key; the server action revalidates the original scope and forwards the key to GraphQL.
The media card no longer owns ephemeral per-dialog retry keys.

EAV save batches are constrained to the currently loaded effective Product form, excluding
disabled and variant-only attributes. Saving is blocked while the selected category form is
unavailable. Integer controls reject fractional and unsafe values instead of truncating
them, and datetime-local controls convert between local wall time and ISO instants without
displaying UTC as local time.

Focused regressions cover image write recovery, category-schema filtering, integer parsing,
and datetime-local round trips. They are authored but unrun; no build or browser behavior
is certified.

## Architecture

- **Host Integration**: Catalog registers Products, Categories and Attributes.
  Brand, Bundles and Relations each register their own guarded admin routes.
  Product edits continue to own product-to-brand bindings; when Brand is
  unavailable the editor omits that field from new saves.
- **Backend Boundary**: Communicates with the async-graphql catalog schema via `graphqlRequest` with tenant and session token propagation.
- **Shared FFA Primitives**: Renders data using `@/widgets/data-table`, `@/shared/ui/shadcn/*`, and Project Fluent translations.

## Catalog pagination input boundary (2026-11-22)

The Product-owned `normalizeProductAdminPagination` utility clamps both server-route and
transport pagination to the Product read contract (page 1..2,147,483,647 and page size
1..100, default 20). Invalid URLs are canonicalized before the shared Next table reads
`page`/`perPage`, preventing the URL-backed table from displaying a different page
size than the GraphQL result. Direct module `listProducts` callers apply the same
bounds. The status picker uses the Product owner's single-status filter and columns do not offer
sorting that the server query does not implement. Existing invalid status deep links are
canonicalized (or removed) before the table reads them. The Next catalog uses the canonical Product-owned `adminProductCatalog` GraphQL read.
Its server route accepts `category_id`, `attribute_filters`, `sort_by`, and
`sort_direction` query parameters in addition to the visible title/status/vendor filters,
matching the Leptos owner contract. The shared table receives the resolved page-size default
so its URL state and server result agree; scalar text filters stay scalar when restored from
the URL. Focused source
regressions in `src/product-list-pagination.test.mjs` and
`src/data-table-shell-pagination.test.mjs` are authored but unrun; no build or browser
behavior is certified.

## Admin catalog filter and facet contract (2026-11-22)

The dashboard product route now renders server-backed category, typed-attribute, and
sort controls plus value-count facets. Category choices are restricted to structural
categories; attribute choices are limited to filterable attributes with Product or Both
scope. Facet requests reuse the current search, status, vendor, category, and attribute
filters while deliberately omitting pagination, so counts describe the full filtered
catalog rather than only the visible page. Facet links reset the page to 1 and preserve
the selected page size and unrelated filters. The facet request is bounded to the first
eight filterable attribute codes. Option/facet transport failures degrade to empty filter
metadata without hiding an otherwise successful product list.

## Catalog URL reconciliation and selection identity (2026-11-23)

The table's URL-backed filter state is reconciled on browser Back/Forward, without
overwriting local edits on unrelated renders while a debounce is pending.
Product rows are keyed by owner Product IDs, so a checkbox selection from one
server page cannot be reassigned to a different Product on another page.
The Product table explicitly receives the server-normalized page size; category,
attribute and sort inputs remount with new URL-driven default values after
facet navigation. These source changes and their regressions have not been
runtime-verified.

## Facet selection consistency (2026-11-23; source only)

The Next catalog normalizes `code=value` whitespace at the URL read boundary,
matching the Product owner's parser, so a manually typed selection can be
recognized and removed with the counted facet toggle. The maximum eight
enumerated facets favor attributes with current selections before otherwise
eligible options, keeping their clear controls visible in large schemas.
Source regression guards are authored; runtime tests were not executed.

## Debounced filter navigation safety (2026-11-23; source only)

Browser Back/Forward invalidates pending column-filter debounces at the
`popstate` event, before the App Router's new server props commit. Ordered
signatures track overlapping local filter writes, with live nuqs values
overlaid on server route props so local state is recognized before the RSC
refresh. An older route response does not discard a newer edit, while a newer
committed route supersedes earlier writes. Source regression coverage is
authored; no runtime test or build has been run.

### Media gallery owner refresh (2026-12-13; source only)

The gallery renders the current Product owner snapshot rather than retaining the
initial images in React state across router refresh. The Media picker reloads
when reopened, reports failures, clears a confirmed selection, and rejects nil
asset IDs. Upload remains in Media; source regression is unrun.

## Durable catalog lifecycle batches (source only)

The mounted catalog now supports row and current-page selected-row publication,
draft, archive and deletion. A destructive action requires explicit confirmation.
A maximum of 256 distinct canonical Product UUIDs, one original locale and one
idempotency UUID per item are frozen in a bounded localStorage batch before the
first owner command. The stable `catalog_recovery` URL marker survives batch
rotation; a distinct attempt UUID changes only when the previous batch is
terminal. Missing or changed storage with an existing marker fails closed.
Each confirmed or definitively rejected item is readback-persisted before the next
item; unknown outcomes stop the suffix. Explicit resume sends the first pending
item with its original key, and confirmed/rejected items are not resent. The
recovery panel and terminal counts remain available without a successful list
read or the original selection. Status updates retain the existing grid semantics
(no optimistic revision), and the batch is not a server-side atomic transaction.

For Next Product document, Media, Axes, Variant and catalog journal writes,
`productWriteLockName` supplies one same-origin Web Lock per tenant/actor, not
one lock per URL intent. New editor commands read other pending editor intents and
the catalog target list under that lock; new catalog commands read matching
editor journals. Explicit replay is not blocked by a sibling pending record.
No lock or inaccessible storage means no owner command. Existing per-intent
editor storage and terminal evidence are preserved, and stale document paths or
markers cannot settle the browser journal. The catalog compares the active
session authority and original storage predecessor before acknowledging each
item. Other tabs observe catalog progress through storage events.

Confirmed Product journal writes now publish a small, strict BroadcastChannel message
(shared with Leptos) containing only tenant, actor, Product and per-tab sender UUIDs.
An already-open peer editor fences new writes and asks the owner to reload; request
bodies and credentials are never broadcast. The notification is advisory, not a
lock or durable presence record. Product document updates still rely on the owner's
expected-revision compare-and-swap when a notification is unavailable or missed.
Only updated clients on the same origin participate; other origins/devices, other
actors, unjournaled owner operations (e.g. optional relations/bundles/pricing) and
already-open old builds are not coordinated. Current-page selection deliberately
resets on route/filter changes; it does not imply a cross-page select-all. Tests
are authored but unrun: no typecheck, build, browser execution or owner receipt
certification is claimed.

### Product gallery cover

The Product editor labels the first attachment as the cover. “Set as cover”
moves an existing attachment to the front using the existing full-order write.
“Attach as the cover” inserts the new Media reference at position zero.
Both operations replay the exact saved Product write; the remaining images keep
their relative order. The catalog thumbnail and the first image on the product
page read that same persisted order.
