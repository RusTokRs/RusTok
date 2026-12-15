'use client';

import {
  type ColumnDef,
  type PaginationState,
  type ReactTable,
  type RowData,
  type StockFeatures
} from '@tanstack/react-table';
import type { GridLayoutOptions } from '@iu/GridLayout';
import type { GridBulkOptions } from '@iu/GridBulkActions';
import { GridLayoutReset } from '@iu/StaticGrid';
import { calculatePageCount } from '@rustok/ui-grid';
import { useQueryState } from 'nuqs';
import * as React from 'react';

import { useDataTable } from '@/shared/hooks/use-data-table';
import { parseAsPositiveSafeInteger } from '@/shared/lib/parsers';
import { DataTable } from './data-table';
import { DataTableSkeleton } from './data-table-skeleton';
import { DataTableToolbar } from './data-table-toolbar';

/**
 * The one client shell every paginated admin table uses.
 *
 * Before this component each table repeated the same four decisions — read the page size from the
 * route, compute the page count, configure `useDataTable` (`shallow: false`, a debounce), and render
 * the toolbar — and they drifted: page sizes of 20/10/12, debounces of 500/300, and `Math.ceil(x/y)`
 * next to `Math.max(1, Math.ceil(x/y))`, which yields a page count of zero for an empty result set.
 * The shell keeps the decisions in one place, so a table only supplies its data, its columns and its
 * toolbar extras.
 */
export interface DataTableShellProps<
  TData extends RowData = any
> extends GridLayoutOptions {
  data: TData[];
  columns: ColumnDef<StockFeatures, TData, any>[];
  ariaLabel?: string;
  emptyMessage?: string;
  /** Enable header sorting only when its order can be applied to the data. */
  enableSorting?: boolean;
  /** Allow operators to reorder columns. Defaults to true. */
  enableColumnReordering?: boolean;
  /**
   * Server-reported row total when the table paginates on the server; defaults to the rows given,
   * so a client-paginated table needs no second source of truth.
   */
  totalItems?: number;
  /** Paginate a complete owner collection locally, rather than a fetched server page. */
  clientPagination?: boolean;
  /** Offer infinite scrolling over the complete client collection. */
  allowInfiniteScroll?: boolean;
  /** Rows per page before the user changes it; the route keeps the choice across reloads. */
  defaultPageSize?: number;
  /** Page index and size from the server response that supplied these rows. */
  serverPagination?: PaginationState;
  /** Stable owner identity; prevents a selection on page N selecting a different row on page N+1. */
  getRowId?: (row: TData, index: number) => string;
  bulk?: GridBulkOptions<TData>;
  /** Complete server route state; lets pending filters detect facet/category navigation. */
  routeQuery?: Record<string, string>;
  /** Filter-input debounce before the route is rewritten. */
  debounceMs?: number;
  /** Renders the loading skeleton instead of the table. */
  isLoading?: boolean;
  /** Columns the skeleton draws; defaults to the column definitions given. */
  skeletonColumns?: number;
  /** Rows the skeleton draws. */
  skeletonRows?: number;
  /** Replaces the standard count-based pagination, e.g. for lists paged by cursor. */
  pagination?: React.ReactNode;
  /** Show the navigation footer for this table. */
  showPagination?: boolean;
  /** Toolbar extras (bulk actions, "new" buttons) rendered inside the standard toolbar. */
  children?: React.ReactNode;
  /** Toolbar actions depending on the live table selection. */
  renderToolbar?: (table: ReactTable<StockFeatures, TData>) => React.ReactNode;
}

export function DataTableShell<TData extends RowData = any>({
  data,
  columns,
  ariaLabel,
  emptyMessage,
  enableSorting,
  enableColumnReordering = true,
  layoutKey,
  stickyHeader,
  stickyStartColumn,
  stickyEndColumn,
  totalItems,
  clientPagination = false,
  allowInfiniteScroll = false,
  defaultPageSize = 20,
  serverPagination,
  getRowId,
  bulk,
  routeQuery,
  debounceMs = 500,
  isLoading,
  skeletonColumns,
  skeletonRows = 5,
  pagination,
  showPagination,
  children,
  renderToolbar
}: DataTableShellProps<TData>) {
  const [pageSize] = useQueryState(
    'perPage',
    parseAsPositiveSafeInteger.withDefault(defaultPageSize)
  );
  const rowCount = typeof totalItems === 'number' ? totalItems : data.length;
  const resolvedPagination = clientPagination ? undefined : serverPagination;
  const pageCount = calculatePageCount(
    rowCount,
    resolvedPagination?.pageSize ?? pageSize
  );

  const { table, resetLayout } = useDataTable({
    data,
    columns,
    layoutKey,
    enableColumnReordering,
    enableSorting,
    getRowId,
    routeQuery,
    pageCount,
    serverPagination: resolvedPagination,
    rowCount: clientPagination ? undefined : rowCount,
    clientPagination,
    showPagination,
    // Keep the table's own URL parser on the same default as the shell's
    // page-count calculation and the server-rendered first result.
    initialState: { pagination: { pageIndex: 0, pageSize } },
    shallow: clientPagination,
    debounceMs
  });

  if (isLoading) {
    return (
      <DataTableSkeleton
        columnCount={skeletonColumns ?? columns.length}
        rowCount={skeletonRows}
      />
    );
  }

  return (
    <DataTable
      table={table}
      pagination={pagination}
      showPagination={showPagination}
      allowInfiniteScroll={
        clientPagination && !!getRowId && allowInfiniteScroll
      }
      scrollScopeKey={layoutKey}
      ariaLabel={ariaLabel}
      emptyMessage={emptyMessage}
      enableColumnReordering={enableColumnReordering}
      enableColumnResizing={!!layoutKey}
      stickyHeader={stickyHeader}
      stickyStartColumn={stickyStartColumn}
      stickyEndColumn={stickyEndColumn}
      bulk={
        getRowId && (bulk?.mode === 'server' || clientPagination)
          ? bulk
          : undefined
      }
    >
      <DataTableToolbar table={table}>
        {children}
        {renderToolbar?.(table)}
        <GridLayoutReset onReset={resetLayout} />
      </DataTableToolbar>
    </DataTable>
  );
}
