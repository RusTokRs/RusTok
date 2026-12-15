# rustok-grid-leptos

SSR-first Leptos 0.8 adapter for [`rustok-grid`](..).

For component contracts, public interfaces, and accessibility invariants, see [CRATE_API.md](CRATE_API.md).

Provides the interactive `<DataGrid />` component with movable and resizable column headers, a per-column filter row, a toolbar with column visibility, selection management, and pagination (classic or infinite scroll).

The crate is a *thin* adapter: it owns no business rules, all state transitions come from `rustok-grid`.

## Data flow

`<DataGrid />` is **uncontrolled by default, controlled on demand** — filters, sort, selection and pagination can each be passed in as an `RwSignal`, otherwise they are created locally.

Pagination has two modes, selected implicitly:

| | client-side (no `on_page_change`) | server-side (`on_page_change` provided) |
| --- | --- | --- |
| `data` | full data set | current page only |
| `pagination.total` | derived from `data` by the grid | **must be supplied by the caller** (otherwise the grid can only know about page 1) |
| slicing | done by the grid (`GridPagination::slice_bounds`) | done by the caller |
| callbacks | — | receive the *clamped, effective* page, never an out-of-range number |

Set `allow_infinite_scroll=false` when fetching numbered pages that replace,
rather than append to, the visible rows.

For a complete collection, the **Pages / Infinite scrolling** picker keeps
earlier rows available when entering continuous mode from a later page.
The scroll area preserves the visible row on entry, appends the next page
when its end marker comes into view, and retains the **Load more** button.
Returning to numbered mode opens the page containing the visible row. A
server-backed collection supplies and appends its own pages.

For a known total, the footer offers page numbers and direct navigation to
any valid page. Set `show_page_numbers=false` to keep only the compact
previous/next controls. Set `show_pagination=false` to hide the footer. In
that mode the local grid renders its entire collection, and the server grid
renders the page the caller supplies. Cursor pages keep previous and next
actions, and the size picker appears when the grid or caller can apply a
new size.

## Sorting

Header sorting is only *offered* when it can change the rows, so a column never grows an affordance
that does nothing:

| call site | header | who orders the rows |
| --- | --- | --- |
| `sort_cell` provided | sort button + `aria-sort` | the grid: `(row, column) -> CellValue`, ordered by the core comparator through `SortState::sort_items` |
| `on_sort_change` provided | sort button + `aria-sort` | the caller (it re-queries) |
| neither | plain column label | nobody — and the header says so |

`sort_cell` keys are resolved once per row before the sort, so the comparison itself does not
allocate; equal keys keep their input order.

## Locale

Grid chrome comes from `GridMessages`. Locale resolution starts with the explicit
`messages` prop, then checks the host's `GridLocale` and `UiRouteContext.locale`
before falling back to the default catalog.

## Column order

In interactive builds, drag the grip in a column header to another movable column.
Focus the grip and press Left or Right to move one position, or Home or End to
move to either end. The order belongs to the mounted grid. Selection, action,
pinned and hidden columns keep their slots during a move. The localized
**Reset column order** button restores declaration order and preserves the grid's
current visibility, sizing, filters, sorting, selection and page.

Set `enable_column_reordering=false` on any `DataGrid` whose columns should
always follow declaration order. The grips and reset button are hidden. Row
sorting, column resizing and other grid controls remain available.

```rust,ignore
view! {
    <DataGrid
        columns=columns
        data=rows
        key_fn=|row: &Row| row.id.clone()
        cell_renderer=render_cell
        enable_column_reordering=false
    />
}
```

## Saved layouts and sticky columns

Supply `layout_key` to save column order, widths and visibility in browser
storage. Use a stable key unique to the table and the user/tenant scope.
The browser restores the layout after hydration. New columns keep their
declared positions and visibility, and saved widths are clamped to the
current bounds. The toolbar can reset the entire layout to its initial
state. Filters, selection and row values stay out of browser storage.

Set `sticky_header=true` to keep the title and filter rows visible in a
bounded vertical scroll region. Supply a column ID in `sticky_start_column`
and/or `sticky_end_column` to fix one visible column at each logical edge
when scrolling horizontally. Start takes precedence if both IDs are equal.
The header, filter and data cells use the same positions. These options
apply to admin and storefront instances of the component.

## Bulk selection and CSV

On a local grid over the full filtered collection, `enable_select_all_results=true`
adds a separate action that selects the matching stable row IDs. The header
checkbox continues to act on the current page. The broad selection is cleared
when its filters or matching ID set change.

Pass `export_columns` containing `GridExportColumn` values with explicit column
IDs and text projections. Export uses matching visible columns in table order
and exports the selected results when there is a selection. Without a selection
it exports the entire supplied filtered collection.

For server pages, the caller can provide `on_select_all_results` and
`on_export_results`. These actions receive the applied column filters, sort
and explicit selection as `GridResultScope`. The caller combines those with
the rest of its applied query, verifies authorization and resolves results
for the current scope. It owns any async loading state, selection update and
export response.

## Column widths and CSP

Column geometry is emitted as a presentational `<colgroup><col width="…">` hint, not as a `style`
attribute: hosts serve UI documents with `style-src-attr 'none'`, which silently drops inline widths
and turns resizing into a no-op that only shows up in production. The table is `table-fixed`, so the
hints are authoritative — with auto layout a single wide cell would win over the hint and dragging a
column edge would look broken. Browsers distribute the remainder of the container width
proportionally, so a stored width is a weight, not a guarantee to the pixel. Keep the grid free of
inline styles for the same reason.

## SSR

Nothing that affects the first paint happens in an `Effect` (effects never run on the server): totals and page slices are derived signals, so the server-rendered markup matches the hydrated one. `web-sys` pointer/keyboard code only runs from event handlers, which never fire during SSR.

## Rendering & reactivity

- Rows are rendered with a keyed `<For>` (`key_fn`), so a data refresh does not rebuild every row and in-progress DOM state survives.
- `columns` is held in a signal and passed to the header and the rows, so toggling column visibility or dragging a column edge re-renders only what changed.
- Filter inputs are semi-controlled: local state while a 250 ms debounce is pending, but externally applied values (reset, restored state) are adopted immediately.

## Accessibility

- `<th scope="col">` with a live `aria-sort`, and sorting is triggered by a real `<button>` (keyboard operable).
- Resize handles follow the WAI-ARIA *window splitter* pattern: `role="separator"`, `tabindex="0"`, `aria-valuemin/valuenow/valuemax`, Arrow keys (±16 px) and Home/End.
- A pointer resize takes pointer capture on the handle, so the drag survives a cursor that leaves the 8 px handle. A drag starts only when the capture was taken: without it a release outside the handle would never reach the handle and the drag would stay active. The browser releases the capture after `pointerup` and `pointercancel`; the handle does not release it itself. The keyboard path does not depend on capture.
- The header checkbox exposes the `indeterminate` state for a partially selected page; all checkboxes and filter controls have accessible names.
- Pagination lives in a `<nav aria-label="Pagination">`; infinite mode exposes a keyboard-reachable **Load more** button alongside its intersection-observer sentinel. The row-count summary and the loading/empty row are `aria-live="polite"`.
- The columns popover is closed by a backdrop click or `Escape` and reports `aria-expanded`.
