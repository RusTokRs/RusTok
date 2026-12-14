'use client';

import {
  type ColumnDef,
  type PaginationState,
  type ReactTable,
  type RowData,
  type StockFeatures
} from '@tanstack/react-table';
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
export interface DataTableShellProps<TData extends RowData = any> {
  data: TData[];
  columns: ColumnDef<StockFeatures, TData, any>[];
  ariaLabel?: string;
  emptyMessage?: string;
  /** Enable header sorting only when its order can be applied to the data. */
  enableSorting?: boolean;
  /**
   * Server-reported row total when the table paginates on the server; defaults to the rows given,
   * so a client-paginated table needs no second source of truth.
   */
  totalItems?: number;
  /** Paginate a complete owner collection locally, rather than a fetched server page. */
  clientPagination?: boolean;
  /** Rows per page before the user changes it; the route keeps the choice across reloads. */
  defaultPageSize?: number;
  /** Page index and size from the server response that supplied these rows. */
  serverPagination?: PaginationState;
  /** Stable owner identity; prevents a selection on page N selecting a different row on page N+1. */
  getRowId?: (row: TData, index: number) => string;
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
  totalItems,
  clientPagination = false,
  defaultPageSize = 20,
  serverPagination,
  getRowId,
  routeQuery,
  debounceMs = 500,
  isLoading,
  skeletonColumns,
  skeletonRows = 5,
  pagination,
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

  const { table } = useDataTable({
    data,
    columns,
    enableSorting,
    getRowId,
    routeQuery,
    pageCount,
    serverPagination: resolvedPagination,
    rowCount: clientPagination ? undefined : rowCount,
    clientPagination,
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
      ariaLabel={ariaLabel}
      emptyMessage={emptyMessage}
    >
      <DataTableToolbar table={table}>
        {children}
        {renderToolbar?.(table)}
      </DataTableToolbar>
    </DataTable>
  );
}
