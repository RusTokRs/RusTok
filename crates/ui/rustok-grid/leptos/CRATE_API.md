# rustok-grid-leptos / CRATE_API

## Purpose
`rustok-grid-leptos` is the Leptos 0.8 SSR-first adapter for the framework-agnostic `rustok-grid` library. It translates headless grid state, column geometry, and filtering into accessible Leptos component views and DOM event listeners with full hydration parity.

## Architecture & Responsibilities
- **Leptos Component View Adapter**: Renders `<DataGrid>` roots, header rows, filter rows, table rows, and pagination bars.
- **SSR & Hydration Parity**: Server and client begin with the declared layout. Browser preferences apply after hydration.
- **WAI-ARIA Accessibility**: Binds grid table semantics, `aria-sort`, `aria-selected`, column header IDs, and keyboard navigation keys.
- **Pointer & Keyboard Resizing**: Integrates `ColumnResizeHandle` with pointer capture and keyboard step events for accessible column resizing.
- `DataGrid` uses the same column order and sticky positions for headers, filters and data cells. Pointer and keyboard controls update the order for the mounted grid, and the toolbar restores declaration order.
- **Controlled & Uncontrolled State Integration**: Supports both uncontrolled self-managed state and controlled external signal state with `on_*_change` notification callbacks.

## Public Surface
### Primary Components
- `DataGrid`: Root Leptos DataGrid view component managing reactive signals, header, filter row, data rows, and pagination bar.
- `DataGrid` enables column reordering by default. Set `enable_column_reordering=false` for a table with a fixed column order.
- `DataGrid` optionally restores column order, visibility and widths from browser storage using a caller-scoped `layout_key`. The toolbar also resets those settings together.
- `sticky_header` gives the grid a bounded vertical scroll region. `sticky_start_column` and `sticky_end_column` accept one column ID per logical edge. All three default to disabled.
- `GridHeader`: Table header rendering column cells, sort toggles, and resize handles.
- `GridFilterCell`: Input component for column-level filter values (Text, Select, Range, Boolean).
- `GridRow`: Table row component rendering cell values and selections.
- `GridPaginationBar`: Bottom pagination bar rendering numbered shortcuts, direct navigation, previous/next actions and a page-size selector. Set `show_page_numbers=false` for previous/next only, or `show_pagination=false` on the grid to hide its footer.
  For `DataGrid` and `GridPaginationBar`, `allow_infinite_scroll=false` keeps numbered navigation on the supplied page even when the supplied mode is infinite.
- `GridCursorPagination`: Previous/next callbacks for a server page without a known total. Pass it to `DataGrid` via `cursor_pagination`.
- `DataGrid` retains mounted rows by owner ID and resolves cell data and row actions against the current visible page.
- `GridToolbar`: Grid action bar for global search, bulk selection actions, and facet toggles.
- `ColumnResizeHandle`: Pointer and keyboard accessible resize gripper.
- `GridExportColumn`: Explicit mapping from an allowed column ID to the CSV text value of a row. CSV export uses the visible columns with projections in table order for the supplied filtered collection.
- `GridResultScope`: Applied column filters, sort and explicit selection sent to optional server-owned selection and export callbacks.

### Re-exported Core Types
- `GridState`: Unified state composite.
- `GridColumnDef`: Column definition builder. `pinned` marks a **structural** column (row selection, row actions), so it stays out of the toolbar's column menu and is always visible. Sticky positioning is configured on `DataGrid` by column ID.
- `ColumnWidth` / `ColumnWidths`: Width specifications.
- `CellValue`: Variant row data model and the vocabulary a call site maps
  `(row, column)` onto for filtering and client-side sorting.
- `ColumnFilters`: Filter state map.
- `SortState`: Sort specification (single column, `None`/`Asc`/`Desc`).

### Locale Context
- `GridLocale`: Ambient locale handle (`Signal<Option<String>>`) for every grid below the providing owner.
- `provide_grid_locale`: Provides `GridLocale` once; `DataGrid` falls back to it when no explicit `messages` catalog is passed.
- `use_grid_locale` reads the ambient grid locale, then the effective locale from `UiRouteContext`.
- `GridPagination`: Pagination state.
- `RowSelection`: Selection tracker.

## Invariants & Guarantees
- **Hydration & SSR Stability**: State machine renders identically on server and client without effect-driven hydration mismatches.
- The Leptos and Dioxus adapters share headless grid contracts. Interactive column reordering is available in the Leptos and Next.js grids.
- **Accessible Keyboard Controls**: Column resizing (`ColumnResizeHandle`) and header sorts support arrow keys and standard WAI-ARIA grid keys.
- **Boundary Isolation**: Acts purely as a visual and DOM event adapter over `rustok-grid` state primitives without holding private domain logic.

## Dependencies & Boundaries
- **Direct Dependencies**:
  - `rustok-grid`: Framework-agnostic DataGrid state machine and column math core.
  - `rustok-ui-core` supplies the effective route locale.
  - `rustok-ui-leptos` supplies the reset button and column grip icon.
  - `leptos`: Leptos 0.8 reactive primitives, view macro, signals, and SSR/hydration support.
  - `leptos-use`: Composable reactive hooks for browser events and layout measurements.
  - `web-sys`: Web DOM APIs for element geometry and keyboard/pointer events.
- **Zero Host Coupling**: Can be used in any Leptos 0.8 SSR, CSR, or hybrid application.
