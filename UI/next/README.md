# Next IU

Next.js (React) component implementation, aligned with IU tokens and API contracts.


## Data tables

`StaticGrid.tsx` contains the shared React table primitives and the static grid
renderer. Next Admin and the storefront provide typed rows, stable identities,
column renderers and accessible names. Use `renderRowDetails` for optional
content across the columns of an expanded row. Next Admin owns route state
and server pagination through its table shell.

Both renderers use the same controls for column order. Drag a header grip to
another movable column or focus it and use the arrow keys. The localized
**Reset column order** button restores declaration order. The setting belongs to
each mounted table.

To keep a table's declared column order, pass `enableColumnReordering={false}`
to that `DataTableStatic` on either host or to `DataTableShell` in Next Admin.
This hides the grips and the reset button and preserves row sorting.

```tsx
<DataTableStatic
  rows={rows}
  columns={staticColumns}
  enableColumnReordering={false}
/>
<DataTableShell
  data={rows}
  columns={paginatedColumns}
  enableColumnReordering={false}
/>
```

Next Admin's table hook supports numeric and calendar ranges. Range bounds stay
in order in the URL, including an empty bound for a one-sided date range.
For client-side pagination the default date filters include the whole selected
calendar day. A column can supply its own `filterFn`.

### Pagination

`DataTableStatic` accepts optional `pagination`. Use `{ mode: 'local', pageSize: 20 }`
with a complete collection and a stable `getRowKey`. Use `{ mode: 'paged', page, pageCount,
onPageChange }` when the owner supplies the current page. A cursor endpoint uses
`{ mode: 'cursor', onPrevious, onNext }` and renders the supported directions. All three use
`GridPagination`. Numbered pages expose a page jump and a condensed series of page buttons.

`DataTableShell` uses the same pager. For a cursor endpoint pass
`pagination={<DataTableCursorPagination onNext={loadMore} />}` with the real navigation
callbacks. Omitting the `DataTableStatic` pagination option displays all supplied rows.
Set `showPagination={false}` on an admin shell to hide the footer and show
all supplied rows from a local collection.

For a complete collection with stable row IDs, opt into the **Pages / Infinite
scrolling** picker with `allowInfiniteScroll` on `DataTableShell`, or set
`pagination={{ mode: "local", pageSize: 20, allowInfiniteScroll: true }}` on
`DataTableStatic`. Pass `scopeKey` in local pagination if the owner can switch
collections without remounting the table.

Infinite mode expands the displayed window above or below the current page.
Prepending preserves the visible row and its offset. The footer also provides
explicit load buttons. Returning to numbered mode opens the page containing
the visible row. The mode is local to the mounted table. Server-provided
numbered and cursor pages use the navigation supplied by their owner.

### Saved layouts and fixed positions

Pass `layoutKey` to save order, visibility and widths in browser storage. A module owns the
stable key and, for authenticated tables, includes the host, tenant, current user and specific
table. Storage contains presentation choices. Reset table layout restores the declared
defaults. Tables with no key use mount-local preferences.
Unavailable storage leaves the table interactive, and a changed schema ignores stale columns.
Use `stickyHeader`, `stickyStartColumn` and `stickyEndColumn` for the header and one
visible column at each logical edge. Column widths use `colgroup` geometry.

### Bulk selection and CSV

Enable `bulk` with a stable row identity. For the whole filtered collection use
`{ mode: 'local' }` with local paging and complete results. An optional `csv` configuration
provides the filename and explicitly allowed column IDs, headings and values. The
CSV projects those columns in their current visible order. `renderActions(selection)`
receives the active selection, so the owner can render its own supported actions.
The export covers the selected rows or the full filtered collection when the selection is empty.
Next Admin's ordinary `renderToolbar` continues to render its regular actions.
Bulk actions that use the filtered selection belong in `bulk.renderActions`.

For server pages use `{ mode: 'server', filterKey, filteredCount }`. `filterKey` identifies
the full effective filter and owner scope. The server export callback or owner action receives
explicit row IDs or a filtered selection with excluded IDs. The owner resolves the query
and authorizes the operation. The shared table does not fetch other pages to count or export them.

Run `npm --prefix apps/next-admin run test:grid` for the shared renderer tests.
