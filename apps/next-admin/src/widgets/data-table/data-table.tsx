import {
  type ReactTable,
  type RowData,
  type StockFeatures,
  flexRender
} from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import type * as React from 'react';

import { DataTablePagination } from './data-table-pagination';
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  useColumnOrder
} from '@iu/StaticGrid';
import { stickyEdge, type GridLayoutOptions } from '@iu/GridLayout';
import { GridResizeHandle } from '@iu/GridResizeHandle';
import { GridPagination } from '@iu/GridPagination';
import { useGridScroll } from '@iu/GridScroll';
import {
  GridBulkActions,
  GridSelectionCheckbox,
  useGridBulkSelection,
  type GridBulkOptions
} from '@iu/GridBulkActions';
import { createPagination, getClampedColumnWidth } from '@rustok/ui-grid';

function isSelectionColumn(id: string) {
  return id === 'select' || id === '__checkbox';
}

interface DataTableProps<TData extends RowData = any>
  extends React.ComponentProps<'div'>, Omit<GridLayoutOptions, 'layoutKey'> {
  table: ReactTable<StockFeatures, TData>;
  actionBar?: React.ReactNode;
  ariaLabel?: string;
  emptyMessage?: string;
  enableColumnReordering?: boolean;
  enableColumnResizing?: boolean;
  bulk?: GridBulkOptions<TData>;
  /** Replaces the count-based pagination, for lists paged by cursor. */
  pagination?: React.ReactNode;
  showPagination?: boolean;
  allowInfiniteScroll?: boolean;
  scrollScopeKey?: string;
}

export function DataTable<TData extends RowData = any>({
  table,
  actionBar,
  ariaLabel,
  emptyMessage,
  enableColumnReordering = true,
  enableColumnResizing = false,
  stickyHeader = true,
  stickyStartColumn,
  stickyEndColumn,
  bulk: bulkOptions,
  children,
  pagination,
  showPagination = true,
  allowInfiniteScroll = false,
  scrollScopeKey
}: DataTableProps<TData>) {
  const t = useTranslations('data-table');
  const primarySort = table.state.sorting[0];
  const definitions = table
    .getAllFlatColumns()
    .filter((column) => !column.columns.length)
    .map((column) => {
      const pin = column.getIsPinned();
      return {
        id: column.id,
        visible: column.getIsVisible(),
        pinned: pin ? (pin === 'start' ? 'left' : 'right') : null
      } as const;
    });
  const controls = useColumnOrder(
    definitions,
    table.state.columnOrder,
    (ids) => table.setColumnOrder(ids),
    enableColumnReordering
  );
  const edge = (id: string) =>
    stickyEdge(id, stickyStartColumn, stickyEndColumn);
  const visibleColumns = table.getVisibleLeafColumns();
  const { pageIndex, pageSize } = table.state.pagination;
  const scrollEnabled =
    showPagination &&
    pagination == null &&
    allowInfiniteScroll &&
    !table.options.manualPagination &&
    !!table.options.getRowId;
  const scrollTotal = scrollEnabled ? table.getRowCount() : 0;
  const scroll = useGridScroll({
    enabled: scrollEnabled,
    pagination: createPagination(pageIndex + 1, pageSize, scrollTotal),
    scopeKey: scrollEnabled
      ? JSON.stringify([
          scrollScopeKey,
          table.state.columnFilters,
          table.state.sorting
        ])
      : undefined,
    onPageChange: (page) => table.setPageIndex(page - 1)
  });
  const completeRows =
    scroll.active || bulkOptions?.mode === 'local'
      ? table.getPrePaginatedRowModel().rows
      : [];
  const rows = scroll.active
    ? completeRows.slice(scroll.start, scroll.end)
    : table.getRowModel().rows;
  const bulk = useGridBulkSelection(
    bulkOptions?.mode === 'local'
      ? {
          ...bulkOptions,
          filterKey: JSON.stringify([
            bulkOptions.filterKey,
            table.state.columnFilters
          ]),
          csv: bulkOptions.csv && {
            filename: bulkOptions.csv.filename,
            columns: bulkOptions.csv.columns.map((column) => ({
              ...column,
              value: (row: (typeof rows)[number]) => column.value(row.original)
            }))
          }
        }
      : bulkOptions,
    bulkOptions ? rows.filter((row) => row.getCanSelect()) : [],
    bulkOptions?.mode === 'local'
      ? completeRows.filter((row) => row.getCanSelect())
      : [],
    table.options.getRowId ? (row) => row.id : undefined,
    visibleColumns.map((column) => column.id)
  );
  const hasSelectionColumn = visibleColumns.some((column) =>
    isSelectionColumn(column.id)
  );
  const extraCheckbox = bulk && !hasSelectionColumn;
  const pageCheckbox = bulk && (
    <GridSelectionCheckbox
      label={t('select-page')}
      checked={bulk.pageSelected}
      mixed={bulk.pagePartlySelected}
      disabled={!bulk.canSelectPage}
      onChange={bulk.togglePage}
    />
  );
  return (
    <div className='flex flex-1 flex-col space-y-4'>
      {children}
      {controls.reset}
      {bulk && <GridBulkActions model={bulk} />}
      <div className='relative flex min-h-[400px] flex-1'>
        <div className='absolute inset-0 flex overflow-hidden rounded-lg border'>
          <Table
            aria-label={ariaLabel}
            viewportRef={scroll.viewportRef}
            onViewportScroll={scroll.active ? scroll.onScroll : undefined}
            stickyLayout={
              !!(stickyHeader || stickyStartColumn || stickyEndColumn)
            }
            scrollClassName={
              scroll.active
                ? 'h-full overflow-auto [overflow-anchor:none]'
                : 'h-full overflow-auto'
            }
          >
            {enableColumnResizing && (
              <colgroup>
                {extraCheckbox && <col width={40} />}
                {visibleColumns.map((column) => (
                  <col
                    key={column.id}
                    width={
                      table.state.columnSizing[column.id] ??
                      column.columnDef.size
                    }
                  />
                ))}
              </colgroup>
            )}
            <TableHeader
              className={
                stickyHeader ? 'bg-muted sticky top-0 z-30' : undefined
              }
            >
              {table.getHeaderGroups().map((headerGroup) => (
                <TableRow key={headerGroup.id}>
                  {extraCheckbox && headerGroup.depth === 0 && (
                    <TableHead rowSpan={table.getHeaderGroups().length}>
                      {pageCheckbox}
                    </TableHead>
                  )}
                  {headerGroup.headers.map((header) => {
                    const column = header.column;
                    const leaf =
                      !header.isPlaceholder && !header.subHeaders.length;
                    const min = column.columnDef.minSize ?? 20;
                    const max = column.columnDef.maxSize ?? 1000;
                    const width = getClampedColumnWidth(
                      table.state.columnSizing,
                      column.id,
                      column.columnDef.size ?? 150,
                      min,
                      max
                    );
                    return (
                      <TableHead
                        key={header.id}
                        colSpan={header.colSpan}
                        edge={leaf ? edge(column.id) : undefined}
                        aria-sort={
                          !header.isPlaceholder &&
                          primarySort?.id === header.column.id
                            ? primarySort.desc
                              ? 'descending'
                              : 'ascending'
                            : undefined
                        }
                        className='has-[[data-drop-target]]:bg-primary/15'
                      >
                        {bulk && leaf && isSelectionColumn(column.id)
                          ? pageCheckbox
                          : !header.isPlaceholder && (
                              <div className='flex items-center'>
                                {!header.subHeaders.length &&
                                  controls.renderHandle(
                                    header.column.id,
                                    header.column.columnDef.meta?.label ??
                                      header.column.columnDef.header
                                  )}
                                {flexRender(
                                  header.column.columnDef.header,
                                  header.getContext()
                                )}
                              </div>
                            )}
                        {enableColumnResizing &&
                          leaf &&
                          column.getCanResize() && (
                            <GridResizeHandle
                              title={
                                column.columnDef.meta?.label ??
                                (typeof column.columnDef.header === 'string'
                                  ? column.columnDef.header
                                  : column.id)
                              }
                              width={width}
                              min={min}
                              max={max}
                              onResize={(size) =>
                                table.setColumnSizing((previous) => ({
                                  ...previous,
                                  [column.id]: size
                                }))
                              }
                            />
                          )}
                      </TableHead>
                    );
                  })}
                </TableRow>
              ))}
            </TableHeader>
            <TableBody>
              {rows.length ? (
                rows.map((row, index) => {
                  const selected = bulk
                    ? bulk.isSelected(row.id) && row.getCanSelect()
                    : row.getIsSelected();
                  const rowCheckbox = bulk && row.getCanSelect() && (
                    <GridSelectionCheckbox
                      label={t('select-row')}
                      checked={selected}
                      onChange={() => bulk.toggleRow(row.id)}
                    />
                  );
                  return (
                    <TableRow
                      key={row.id}
                      data-state={selected ? 'selected' : undefined}
                      data-grid-scroll-row={
                        scroll.active ? scroll.start + index : undefined
                      }
                    >
                      {extraCheckbox && <TableCell>{rowCheckbox}</TableCell>}
                      {row.getVisibleCells().map((cell) => (
                        <TableCell key={cell.id} edge={edge(cell.column.id)}>
                          {bulk && isSelectionColumn(cell.column.id)
                            ? rowCheckbox
                            : flexRender(
                                cell.column.columnDef.cell,
                                cell.getContext()
                              )}
                        </TableCell>
                      ))}
                    </TableRow>
                  );
                })
              ) : (
                <TableRow>
                  <TableCell
                    colSpan={Math.max(
                      1,
                      visibleColumns.length + (extraCheckbox ? 1 : 0)
                    )}
                    className='h-24 text-center'
                  >
                    {emptyMessage ?? t('empty')}
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </div>
      </div>
      <div className='flex flex-col gap-2.5'>
        {showPagination &&
          (scroll.active && scroll.onModeChange ? (
            <GridPagination
              mode='infinite'
              rangeLabel={t('range', {
                from: scroll.end === 0 ? 0 : scroll.start + 1,
                to: scroll.end,
                total: scrollTotal
              })}
              onModeChange={scroll.onModeChange}
              onLoadPrevious={scroll.onLoadPrevious}
              onLoadMore={scroll.onLoadMore}
            />
          ) : (
            (pagination ?? (
              <DataTablePagination
                table={table}
                onModeChange={scroll.onModeChange}
              />
            ))
          ))}
        {actionBar &&
          table.getFilteredSelectedRowModel().rows.length > 0 &&
          actionBar}
      </div>
    </div>
  );
}
