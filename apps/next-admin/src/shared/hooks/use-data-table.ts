'use client';

import {
  type ColumnDef,
  type ColumnFiltersState,
  type ColumnVisibilityState,
  type PaginationState,
  type RowData,
  type RowSelectionState,
  type SortingState,
  type StockFeatures,
  type TableOptions,
  type TableState,
  type Updater,
  createFilteredRowModel,
  createPaginatedRowModel,
  createSortedRowModel,
  filterFns,
  sortFns,
  stockFeatures,
  useTable
} from '@tanstack/react-table';
import {
  type Parser,
  type UseQueryStateOptions,
  parseAsArrayOf,
  parseAsString,
  useQueryState,
  useQueryStates
} from 'nuqs';
import * as React from 'react';

import { useDebouncedCallback } from '@/shared/hooks/use-debounced-callback';
import { calculatePageCount } from '@rustok/ui-grid';
import {
  getSortingStateParser,
  parseAsPositiveSafeInteger
} from '@/shared/lib/parsers';
import type { ExtendedColumnSort } from '@/types/data-table';

const PAGE_KEY = 'page';
const PER_PAGE_KEY = 'perPage';
const SORT_KEY = 'sort';
const ARRAY_SEPARATOR = ',';
const DEBOUNCE_MS = 300;
const THROTTLE_MS = 50;
const useIsomorphicLayoutEffect =
  typeof window === 'undefined' ? React.useEffect : React.useLayoutEffect;

function columnFiltersSignature(filters: ColumnFiltersState): string {
  return JSON.stringify(
    [...filters].sort((left, right) => left.id.localeCompare(right.id))
  );
}

function routeQuerySignature(query: Record<string, string>): string {
  return JSON.stringify(
    Object.entries(query).sort(([left], [right]) => left.localeCompare(right))
  );
}

function mergeTableStateIntoRouteQuery(
  routeQuery: Record<string, string>,
  filterValues: Record<string, string | string[] | null>,
  page: number,
  perPage: number,
  defaultPageSize: number
): Record<string, string> {
  const query = { ...routeQuery };

  for (const [key, value] of Object.entries(filterValues)) {
    if (value === null) {
      delete query[key];
    } else {
      query[key] = Array.isArray(value) ? value.join(ARRAY_SEPARATOR) : value;
    }
  }

  if (page !== 1 || Object.prototype.hasOwnProperty.call(query, PAGE_KEY)) {
    query[PAGE_KEY] = String(page);
  } else {
    delete query[PAGE_KEY];
  }

  if (
    perPage !== defaultPageSize ||
    Object.prototype.hasOwnProperty.call(query, PER_PAGE_KEY)
  ) {
    query[PER_PAGE_KEY] = String(perPage);
  } else {
    delete query[PER_PAGE_KEY];
  }

  return query;
}

function tableStateSignature(
  page: number,
  perPage: number,
  sorting: SortingState,
  filters: string
): string {
  return JSON.stringify([page, perPage, sorting, filters]);
}

interface UseDataTableProps<TData extends RowData = any>
  extends
    Omit<
      TableOptions<StockFeatures, TData>,
      | 'features'
      | 'state'
      | 'pageCount'
      | 'manualFiltering'
      | 'manualPagination'
      | 'manualSorting'
    >,
    Required<Pick<TableOptions<StockFeatures, TData>, 'pageCount'>> {
  columns: ColumnDef<StockFeatures, TData, any>[];
  /** The supplied collection is complete and the canonical grid owns its page slice. */
  clientPagination?: boolean;
  /** Pagination metadata for the current server result. */
  serverPagination?: PaginationState;
  initialState?: Omit<Partial<TableState<StockFeatures>>, 'sorting'> & {
    sorting?: ExtendedColumnSort<TData>[];
  };
  history?: 'push' | 'replace';
  debounceMs?: number;
  throttleMs?: number;
  clearOnDefault?: boolean;
  enableAdvancedFilter?: boolean;
  scroll?: boolean;
  shallow?: boolean;
  /** Full server route query, including non-table filters such as Product facets. */
  routeQuery?: Record<string, string>;
  startTransition?: React.TransitionStartFunction;
}

export function useDataTable<TData extends RowData = any>(
  props: UseDataTableProps<TData>
) {
  const {
    columns,
    clientPagination = false,
    pageCount = -1,
    serverPagination,
    initialState,
    history = 'replace',
    debounceMs = DEBOUNCE_MS,
    throttleMs = THROTTLE_MS,
    clearOnDefault = false,
    enableAdvancedFilter = false,
    scroll = false,
    shallow = true,
    routeQuery,
    startTransition,
    ...tableProps
  } = props;

  const queryStateOptions = React.useMemo<
    Omit<UseQueryStateOptions<string>, 'parse'>
  >(
    () => ({
      history,
      scroll,
      shallow,
      throttleMs,
      debounceMs,
      clearOnDefault,
      startTransition
    }),
    [
      history,
      scroll,
      shallow,
      throttleMs,
      debounceMs,
      clearOnDefault,
      startTransition
    ]
  );

  const [rowSelection, setRowSelection] = React.useState<RowSelectionState>(
    initialState?.rowSelection ?? {}
  );
  const [columnVisibility, setColumnVisibility] =
    React.useState<ColumnVisibilityState>(initialState?.columnVisibility ?? {});

  const [page, setPage] = useQueryState(
    PAGE_KEY,
    parseAsPositiveSafeInteger.withOptions(queryStateOptions).withDefault(1)
  );
  const [perPage, setPerPage] = useQueryState(
    PER_PAGE_KEY,
    parseAsPositiveSafeInteger
      .withOptions(queryStateOptions)
      .withDefault(initialState?.pagination?.pageSize ?? 10)
  );

  const pagination: PaginationState = React.useMemo(
    () => serverPagination ?? { pageIndex: page - 1, pageSize: perPage },
    [serverPagination, page, perPage]
  );

  const onPaginationChange = React.useCallback(
    (updaterOrValue: Updater<PaginationState>) => {
      const next =
        typeof updaterOrValue === 'function'
          ? updaterOrValue(pagination)
          : updaterOrValue;
      if (next.pageIndex !== pagination.pageIndex)
        void setPage(next.pageIndex + 1);
      if (next.pageSize !== pagination.pageSize) void setPerPage(next.pageSize);
    },
    [pagination, setPage, setPerPage]
  );

  const columnIds = React.useMemo(() => {
    return new Set(
      columns
        .map((column: ColumnDef<StockFeatures, TData, any>) => column.id)
        .filter(Boolean) as string[]
    );
  }, [columns]);

  const [sorting, setSorting] = useQueryState(
    SORT_KEY,
    getSortingStateParser<TData>(columnIds)
      .withOptions(queryStateOptions)
      .withDefault(initialState?.sorting ?? [])
  );

  const onSortingChange = React.useCallback(
    (updaterOrValue: Updater<SortingState>) => {
      if (typeof updaterOrValue === 'function') {
        const newSorting = updaterOrValue(sorting);
        setSorting(newSorting as ExtendedColumnSort<TData>[]);
      } else {
        setSorting(updaterOrValue as ExtendedColumnSort<TData>[]);
      }
    },
    [sorting, setSorting]
  );

  const filterableColumns = React.useMemo(() => {
    if (enableAdvancedFilter) return [];

    return columns.filter(
      (column: ColumnDef<StockFeatures, TData, any>) =>
        column.enableColumnFilter
    );
  }, [columns, enableAdvancedFilter]);

  const filterParsers = React.useMemo(() => {
    if (enableAdvancedFilter) return {};

    return filterableColumns.reduce<
      Record<string, Parser<string> | Parser<string[]>>
    >((acc, column: ColumnDef<StockFeatures, TData, any>) => {
      if (column.meta?.options) {
        acc[column.id ?? ''] = parseAsArrayOf(
          parseAsString,
          ARRAY_SEPARATOR
        ).withOptions(queryStateOptions);
      } else {
        acc[column.id ?? ''] = parseAsString.withOptions(queryStateOptions);
      }
      return acc;
    }, {});
  }, [filterableColumns, queryStateOptions, enableAdvancedFilter]);

  const [filterValues, setFilterValues] = useQueryStates(filterParsers);

  const filterNavigationVersion = React.useRef(0);
  // More than one local route write can be in flight while the server renders.
  // Keep their signatures ordered so an older response cannot invalidate a newer edit.
  const pendingLocalRouteSignatures = React.useRef<string[]>([]);
  const pendingLocalColumnFilterSignature = React.useRef<string | null>(null);

  // Back/Forward is observable before the App Router finishes its render.
  // Invalidate the debounce at popstate time, not only after the new props commit.
  useIsomorphicLayoutEffect(() => {
    const invalidatePendingFilterNavigation = () => {
      filterNavigationVersion.current += 1;
      pendingLocalRouteSignatures.current = [];
      pendingLocalColumnFilterSignature.current = null;
    };
    window.addEventListener('popstate', invalidatePendingFilterNavigation);
    return () =>
      window.removeEventListener('popstate', invalidatePendingFilterNavigation);
  }, []);

  const initialColumnFilters: ColumnFiltersState = React.useMemo(() => {
    if (enableAdvancedFilter) return [];

    return Object.entries(filterValues).reduce<ColumnFiltersState>(
      (filters, [key, value]) => {
        if (value !== null) {
          // Text filters must remain scalar strings for their controlled inputs.
          // Faceted filters already arrive as arrays from their URL parser.
          filters.push({
            id: key,
            value
          });
        }
        return filters;
      },
      []
    );
  }, [filterValues, enableAdvancedFilter]);

  const [columnFilters, setColumnFilters] =
    React.useState<ColumnFiltersState>(initialColumnFilters);

  const currentFilterSignature = columnFiltersSignature(initialColumnFilters);
  // Nuqs updates client state before the server component receives new props.
  // Overlay those live table keys so pending writes are reconciled immediately.
  const currentRouteQuery = routeQuery
    ? mergeTableStateIntoRouteQuery(
        routeQuery,
        filterValues,
        page,
        perPage,
        initialState?.pagination?.pageSize ?? 10
      )
    : null;
  const currentRouteSignature = currentRouteQuery
    ? routeQuerySignature(currentRouteQuery)
    : tableStateSignature(page, perPage, sorting, currentFilterSignature);
  const debouncedSetFilterValues = useDebouncedCallback(
    (values: typeof filterValues, version: number) => {
      // Any route navigation invalidates callbacks scheduled against the old URL.
      if (version !== filterNavigationVersion.current) return;

      const expectedFilters = Object.entries(values)
        .filter(([, value]) => value !== null)
        .map(([id, value]) => ({ id, value }));
      const expectedFilterSignature = columnFiltersSignature(expectedFilters);

      let expectedRouteSignature: string;
      if (currentRouteQuery) {
        const expectedQuery = { ...currentRouteQuery };
        // nuqs does not rewrite the default page when it is already selected.
        if (
          page !== 1 ||
          Object.prototype.hasOwnProperty.call(expectedQuery, PAGE_KEY)
        ) {
          expectedQuery[PAGE_KEY] = '1';
        }
        for (const [key, value] of Object.entries(values)) {
          if (value === null) {
            delete expectedQuery[key];
          } else {
            expectedQuery[key] = Array.isArray(value)
              ? value.join(ARRAY_SEPARATOR)
              : value;
          }
        }
        expectedRouteSignature = routeQuerySignature(expectedQuery);
      } else {
        expectedRouteSignature = tableStateSignature(
          1,
          perPage,
          sorting,
          expectedFilterSignature
        );
      }

      const pendingRouteWrites = pendingLocalRouteSignatures.current;
      // The server props may still describe the route before an earlier local
      // write. Preserve an explicit return to that older signature as a later
      // local navigation instead of mistaking its response for browser history.
      if (
        (expectedRouteSignature !== currentRouteSignature ||
          pendingRouteWrites.length > 0) &&
        pendingRouteWrites[pendingRouteWrites.length - 1] !==
          expectedRouteSignature
      ) {
        pendingRouteWrites.push(expectedRouteSignature);
      } else if (
        expectedRouteSignature === currentRouteSignature &&
        pendingRouteWrites.length === 0 &&
        pendingLocalColumnFilterSignature.current === expectedFilterSignature
      ) {
        // A no-op URL write has no route response to acknowledge it.
        pendingLocalColumnFilterSignature.current = null;
      }

      if (page !== 1) void setPage(1);
      void setFilterValues(values);
    },
    debounceMs
  );

  // Server navigation can change facets/category/page without changing the
  // table's own filter keys. Compare the complete route query when supplied.
  // Local filter writes are recognized so they do not cancel a newer edit.
  const lastUrlRouteSignature = React.useRef(currentRouteSignature);
  useIsomorphicLayoutEffect(() => {
    if (lastUrlRouteSignature.current !== currentRouteSignature) {
      lastUrlRouteSignature.current = currentRouteSignature;
      const matchedLocalNavigation =
        pendingLocalRouteSignatures.current.indexOf(currentRouteSignature);
      if (
        matchedLocalNavigation !== -1 &&
        pendingLocalColumnFilterSignature.current !== null
      ) {
        // A matching local response must not overwrite a newer filter edit
        // whose debounce has not yet reached the router.
        // This navigation supersedes every older local write. Keep only
        // newer signatures that are still expected to reach the router.
        pendingLocalRouteSignatures.current.splice(
          0,
          matchedLocalNavigation + 1
        );
        if (
          pendingLocalColumnFilterSignature.current ===
          columnFiltersSignature(initialColumnFilters)
        ) {
          pendingLocalColumnFilterSignature.current = null;
        }
        return;
      }

      pendingLocalRouteSignatures.current = [];
      pendingLocalColumnFilterSignature.current = null;
      filterNavigationVersion.current += 1;
      setColumnFilters(initialColumnFilters);
    }
  }, [currentRouteSignature, initialColumnFilters]);

  const onColumnFiltersChange = React.useCallback(
    (updaterOrValue: Updater<ColumnFiltersState>) => {
      if (enableAdvancedFilter) return;

      setColumnFilters((prev) => {
        const next =
          typeof updaterOrValue === 'function'
            ? updaterOrValue(prev)
            : updaterOrValue;

        pendingLocalColumnFilterSignature.current =
          columnFiltersSignature(next);

        const filterUpdates = next.reduce<
          Record<string, string | string[] | null>
        >((acc, filter) => {
          if (
            filterableColumns.find(
              (column: ColumnDef<StockFeatures, TData, any>) =>
                column.id === filter.id
            )
          ) {
            acc[filter.id] = filter.value as string | string[];
          }
          return acc;
        }, {});

        for (const prevFilter of prev) {
          if (!next.some((filter) => filter.id === prevFilter.id)) {
            filterUpdates[prevFilter.id] = null;
          }
        }

        debouncedSetFilterValues(
          filterUpdates,
          filterNavigationVersion.current
        );
        return next;
      });
    },
    [debouncedSetFilterValues, filterableColumns, enableAdvancedFilter]
  );

  const clientFeatures = React.useMemo(
    () => ({
      ...stockFeatures,
      filterFns,
      sortFns,
      filteredRowModel: createFilteredRowModel<StockFeatures, TData>(),
      sortedRowModel: createSortedRowModel<StockFeatures, TData>(),
      paginatedRowModel: createPaginatedRowModel<StockFeatures, TData>()
    }),
    []
  );
  const resolvedColumns = React.useMemo(
    (): ColumnDef<StockFeatures, TData, any>[] =>
      clientPagination
        ? columns.map((column) =>
            column.meta?.options && !column.filterFn
              ? {
                  ...column,
                  filterFn: (row, id, values: string[]) =>
                    values.includes(String(row.getValue(id)))
                }
              : column
          )
        : columns,
    [clientPagination, columns]
  );

  const table = useTable({
    ...tableProps,
    features: clientPagination ? clientFeatures : stockFeatures,
    columns: resolvedColumns,
    initialState,
    pageCount: clientPagination ? undefined : pageCount,
    state: {
      pagination,
      sorting,
      columnVisibility,
      rowSelection,
      columnFilters
    },
    defaultColumn: {
      ...tableProps.defaultColumn,
      enableColumnFilter: false
    },
    enableRowSelection: true,
    onRowSelectionChange: setRowSelection,
    onPaginationChange,
    onSortingChange,
    onColumnFiltersChange,
    onColumnVisibilityChange: setColumnVisibility,
    // Route filter writes reset the page when they commit. An eager reset from
    // a local row model can otherwise cancel the filter debounce.
    autoResetPageIndex: false,
    manualPagination: !clientPagination,
    manualSorting: !clientPagination,
    manualFiltering: !clientPagination
  });

  const clientPageCount = clientPagination
    ? calculatePageCount(table.getRowCount(), perPage)
    : undefined;
  React.useEffect(() => {
    if (
      clientPageCount !== undefined &&
      page > clientPageCount &&
      pendingLocalColumnFilterSignature.current === null
    ) {
      void setPage(clientPageCount);
    }
  }, [clientPageCount, page, setPage]);

  return { table, shallow, debounceMs, throttleMs };
}
