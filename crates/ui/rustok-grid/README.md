# rustok-grid

Framework-agnostic DataGrid state machine, column math, and filtering engine for the RusToK platform.

For full contract specifications, public types, and invariants, see [CRATE_API.md](CRATE_API.md).

## Architecture

The headless grid has no web framework dependencies. It uses `serde` for snapshots,
`rustok-ui-i18n` for grid chrome, and the workspace `csv` library to encode exports.

- **Columns**: column definitions, alignment, sizing, and pin configuration.
- **Resize**: column resizing math with min/max clamps (pointer and keyboard).
- **Filters**: column filter specifications (Text, Select, NumberRange, DateRange, Boolean).
- **Cells**: what a grid knows about one row (`CellValue`) — the matching and ordering rules every
  filter and sort shares, so a table maps its rows onto cells instead of writing its own predicate
  and comparator loops.
- **Facets**: server-computed facet descriptors (buckets with counts), the enumerable/open domain split, truncation, and the drill-down rule that excludes a facet's own selection while counting it.
- **Facet panel**: framework-free panel state built from those descriptors — selection markers, rendered counts, bounded/unbounded hints, and the toggle/clear rules every adapter shares.
- **Sorting**: deterministic single-column sort state machine. A server-driven grid forwards it to
  its backend; a grid over locally available rows orders them with `SortState::sort_items`.
- **Selection**: row selection, bulk action tracking, all/partial helpers.
- **Pagination**: dual pagination models (classic paged vs infinite scroll), with overflow-safe
  bounds, one-based display indexes, the fetch `offset()` a server query needs, `slice_items()` for
  client-side paging, and one page-size picker list (`DEFAULT_PAGE_SIZE_OPTIONS`,
  `GridPagination::normalize_page_size_options`) shared by every adapter.
- **State**: unified grid state composite.

## Navigation, layouts and exports

- `pagination_items` returns a compact sequence of page numbers and gaps for a
  known total. `parse_page_number` accepts an existing one-based page; the
  adapter owns the input and localized feedback.
- `GridLayout` carries the order of all known column IDs, hidden IDs and widths.
  `grid_layout_storage_key` namespaces the caller's scope key. Adapters opt into
  browser storage per table, repair snapshots against live definitions, and
  skip data such as active filters, selected rows and page.
- `encode_csv` serializes a declared header and matching-width rows. It quotes
  fields and neutralizes spreadsheet formula prefixes. The adapter or owner
  provides the authorized row set and fields. A server page never represents
  the complete matching data set.

## Invariants

Every type repairs its own state, so no renderer and no server handler has to defend itself against nonsense:

| Type | Invariant |
| --- | --- |
| `ColumnWidth` | `min <= current <= max`; builders and serde deserialization normalize reversed bounds and clamp `current`; `.width(px)` widens the range instead of discarding configured bounds. |
| `ColumnWidths` | Persisted widths are clamped against the *current* column definition on read and on write (`get_clamped` / `set_clamped`); `prune_to` drops the overrides of columns that no longer exist, which `GridState::clamp_widths` does on every clamp. |
| `CellValue` | A non-finite number is `Empty`, never a comparison; `matches` reads only normalized `FilterValue`s and `compare` is a total order (empty < boolean < number < text, text by code point), so no locale or collation can reorder a page between refreshes. |
| `ColumnFilters` | Mutation, `normalize()`, and serde deserialization keep only normalized, non-empty values: text is trimmed, `NaN`/infinite numbers are dropped, and reversed number/date ranges are swapped. "Key present" therefore means "filter active". `set`/`clear` return whether anything actually changed. |
| `SortState` | `column_id` and `direction` are either both set or both unset; deserialization and `normalize()` repair half-filled/blank states. |
| `GridPagination` | `page ∈ 1..=total_pages()`, `page_size >= 1`, `total_pages() >= 1`; serde deserialization and `normalize()` restore the invariants. Page-count ceiling uses quotient/remainder without overflow (`u64` totals), and `go_to_page` returns the *effective* page. |
| `RowSelection` | Ordered (deterministic serialization); `is_all_selected` on an empty page is `false`, `retain_ids` prunes rows that left the data set. |
| `GridFacet` | Construction/deserialization cut buckets at `MAX_GRID_FACET_VALUES` and report truncation; open domains never carry buckets; public-field mutation can be repaired with `normalize()`, `other_selection` excludes the facet's own entries, and panel construction normalizes its snapshot before rendering. |
| `FacetPanel` | Renders at most `MAX_GRID_FACETS` facets, keeps selection order on toggle, and never owns UI copy: labels and markers always come from the adapter. |

`GridState` composes all of the above, normalizes filters/sort/pagination during deserialization and
through `normalize()`, and offers `set_filter()`, `toggle_sort()` and `clamp_widths()` so that a
filter or sort change always resets pagination to page 1. Width overrides require the current column
definitions before they can be clamped.

`GridState::apply_rows(items, cell_of)` is the client-side path: it filters, sorts and pages in that
order and returns `(rows, pagination)`. The caller must retain the returned pagination, whose total
and clamped page describe the filtered rows, before rendering navigation. The order is a contract — paging before sorting would sort one
page, sorting before filtering would sort rows about to be dropped — and the TypeScript twin's
`applyGridRows` uses the same one.

The id of the synthetic selection column is exported as `CHECKBOX_COLUMN_ID` — adapters must never hard-code the string.

## Facets

Facet *counts* belong to the module that owns the data: a grid adapter never counts rows, and a
domain module never renders. The contract in between is this crate:

- the owning module computes buckets (value, label, count) under the current filter set and
  returns them as `GridFacet` values. `GridFacet::from_buckets` enforces the value limit and sets
  `is_truncated`; `GridFacet::open` describes a facet with an unbounded domain (free text,
  numbers, dates) that has a total but no enumerable buckets;
- `FacetDomain` tells the adapter how to render the facet: a dictionary (single or multi select),
  a boolean toggle row, or a free-form input;
- `selection_except` / `GridFacet::other_selection` implement the drill-down rule — a facet is
  counted with every *other* active filter, so its counts describe what the user would get by
  choosing a bucket instead of what is already selected;
- `FacetValue::to_filter_option` / `GridFacet::filter_options` turn buckets into the same
  `FilterOption` vocabulary the filter row already uses, so an adapter renders counts without a
  second code path;
- `FacetPanel::build` turns descriptors plus the active selection into the panel an adapter draws:
  selection markers, rendered counts, the unbounded-domain hint, the truncation hint, and the
  per-facet and panel-wide clear actions. `FacetPanel::toggle` / `clear_key` / `clear` return the
  selection the adapter must persist, so no adapter re-implements the `key=value` vocabulary.
  Copy lives in `FacetPanelLabels` and is supplied per locale by the adapter — this crate ships
  English defaults only as a neutral fallback.

## Adapters

- [`rustok-grid-leptos`](./leptos): SSR-first Leptos 0.8 `<DataGrid />` UI adapter.
- [`rustok-grid-dioxus`](./dioxus): Dioxus 0.7 `DataGrid` UI adapter over the same headless state.
- [Shared Next.js tables](../../../UI/next/README.md#data-tables): React UI for
  Next Admin and the storefront, backed by the TypeScript grid.

For a server page without a total, pass `cursor_pagination` with the available
previous/next callbacks. The adapters render every received row and show the
shared navigation controls. The caller owns paging tokens and server queries.

Both adapters render this crate's state and compute nothing of their own: the page-size picker list
comes from `DEFAULT_PAGE_SIZE_OPTIONS` (re-exported, not repeated), a resize handle is drawn only for
a column that is both `resizable` and flexible, `aria-sort` comes from `SortState::aria_sort_for`, and
the select-all control carries `role="checkbox"` with a tri-state `aria-checked`.

## Parity with the TypeScript twin

[`packages/rustok-ui-grid`](../../../packages/rustok-ui-grid) is the same state machine for the Next
hosts, module by module. Two gates keep the twins from drifting:

- `npm run verify:ui:grid-parity` — the public surface, name by name and in both directions, with an
  explicit reviewed table of renamed twins and justified one-sided symbols (`scripts/verify/verify-ui-grid-parity.mjs`).
- `npm run test:verify:ui:grid-parity` — behaviour, run against the TypeScript package through Node's
  type stripping; the Rust mirror cases live in this crate's `#[cfg(test)]` modules.

## Known Limitations / Pending Implementation

The Leptos adapter's focused SSR regression renders the real grid with the
Leptos executor abstraction and a native local test pool. It verifies page 2/3
slicing and French controls; it does not certify browser focus, keyboard or
hydration behavior. `any_spawner` is a test-only direct dependency of the
adapter and already underlies Leptos reactive tasks.

- **Module admin cores still filter and sort by hand.** `rustok-order`/`rustok-pricing`
  (`admin/src/core/grid.rs`) and `rustok-customer`/`rustok-fulfillment`/`rustok-inventory`/`rustok-product`
  (`admin/src/core.rs`) each carry their own `matches_*_filter` + `filter_*` loop. They agree with
  `CellValue::matches` today, so this is duplicated logic rather than a defect; moving them onto
  `ColumnFilters::retain_matching` / `SortState::sort_items` is the next tracked phase
  (`docs/standards/continuous-review-ledger.md`).
- **Module admin screens do not share a renderer.** The same six crates hand-roll their `<table>`
  markup per adapter instead of using one grid view over this state machine.
- **Grid chrome localization is owner-provided.** Both adapters consume `GridMessages` resolved from the host UI locale, with Fluent catalogs for English, Russian and French. Range values retain exact decimal strings; selection counts use Fluent plural branches. Column/domain labels and facet labels remain caller-owned.
- **Page reset differs by mode between adapters.** The Leptos grid resets to page 1 on a filter or
  sort change in both pagination modes; the Dioxus grid does so only in client-side mode. It is a
  rendering-policy difference the owners of those adapters accept; this crate's `set_filter` /
  `toggle_sort` always reset, and an adapter that keeps route state decides what to persist.

## Verification evidence

The 2026-11-06 Blog reference integration passed 80 Grid library tests and three
Leptos adapter tests, including SSR page 2/3 over a complete client collection
with French range copy. Fluent locale/range/plural cases, scoped Clippy for Grid
and both adapters, and platform UI/i18n parity checks passed. The
[Blog reference plan](https://github.com/RusTokRs/RusTok/blob/9369ab056d95b0c2d10a506ad2b968a4f8cb0645/crates/modules/rustok-blog/docs/implementation-plan.md#integrated-client-and-widget-verification-2026-11-06)
records the combined commands. Mounted browser coverage remains pending.
