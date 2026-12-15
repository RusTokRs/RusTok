'use client';

import {
  type ColumnDef,
  type ColumnFiltersState,
  type ColumnOrderState,
  type ColumnSizingState,
  type ColumnVisibilityState,
  type PaginationState,
  type RowData,
  type RowSelectionState,
  type SortingState,
  type StockFeatures,
  type TableOptions,
  type TableState,
  type Updater,
  constructFilterFn,
  createFacetedMinMaxValues,
  createFacetedRowModel,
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
import { useGridLayout, type GridLayoutColumn } from '@iu/GridLayout';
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
const filterArrayParser = parseAsArrayOf(parseAsString, ARRAY_SEPARATOR);
const DEBOUNCE_MS = 300;
const THROTTLE_MS = 50;
const useIsomorphicLayoutEffect =
  typeof window === 'undefined' ? React.useEffect : React.useLayoutEffect;

const calendarDayFilter = constructFilterFn({
  ...filterFns.inDateRange,
  resolveFilterValue: (value: unknown) => {
    const bounds = Array.isArray(value) ? value : [value, value];
    const timestamps = bounds.map((bound) =>
      typeof bound === 'number' || (typeof bound === 'string' && bound.trim())
        ? Number(bound)
        : Number.NaN
    );
    const [from, to] =
      filterFns.inDateRange.resolveFilterValue?.(timestamps) ?? timestamps;
    const endOfDay = new Date(to).setHours(23, 59, 59, 999);
    return [from, Number.isNaN(endOfDay) ? to : endOfDay];
  }
});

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
  defaultPageSize: number,
  sorting: SortingState
): Record<string, string> {
  const query = { ...routeQuery };

  for (const [key, value] of Object.entries(filterValues)) {
    if (value === null) {
      delete query[key];
    } else {
      query[key] = Array.isArray(value)
        ? filterArrayParser.serialize(value)
        : value;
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

  if (sorting.length || Object.hasOwn(query, SORT_KEY)) {
    query[SORT_KEY] = JSON.stringify(sorting);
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
  layoutKey?: string;
  enableColumnReordering?: boolean;
  /** The supplied collection is complete and the canonical grid owns its page slice. */
  clientPagination?: boolean;
  showPagination?: boolean;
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
    layoutKey,
    enableColumnReordering = true,
    clientPagination = false,
    showPagination = true,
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

  function layoutColumns(
    definitions: Readonly<typeof columns>
  ): GridLayoutColumn[] {
    return definitions.flatMap((column) => {
      if ('columns' in column && column.columns?.length)
        return layoutColumns(column.columns);
      const id =
        column.id ??
        ('accessorKey' in column && typeof column.accessorKey === 'string'
          ? column.accessorKey.replaceAll('.', '_')
          : typeof column.header === 'string'
            ? column.header
            : undefined);
      return id === undefined
        ? []
        : [
            {
              id,
              pinned: initialState?.columnPinning?.start.includes(id)
                ? 'left'
                : initialState?.columnPinning?.end.includes(id)
                  ? 'right'
                  : null,
              canHide:
                column.enableHiding !== false &&
                tableProps.enableHiding !== false,
              width: column.size ?? tableProps.defaultColumn?.size,
              minWidth:
                column.minSize ?? tableProps.defaultColumn?.minSize ?? 20,
              maxWidth:
                column.maxSize ?? tableProps.defaultColumn?.maxSize ?? 1000
            }
          ];
    });
  }

  const {
    layout,
    update: updateLayout,
    reset: resetLayout
  } = useGridLayout(layoutKey, layoutColumns(columns), {
    order: initialState?.columnOrder ?? [],
    hidden: Object.entries(initialState?.columnVisibility ?? {})
      .filter(([, visible]) => !visible)
      .map(([id]) => id),
    widths: initialState?.columnSizing ?? {}
  });

  function updateOrder(updater: Updater<ColumnOrderState>) {
    updateLayout((previous) => ({
      ...previous,
      order: typeof updater === 'function' ? updater(previous.order) : updater
    }));
  }

  function updateWidths(updater: Updater<ColumnSizingState>) {
    updateLayout((previous) => ({
      ...previous,
      widths: typeof updater === 'function' ? updater(previous.widths) : updater
    }));
  }

  function updateVisibility(updater: Updater<ColumnVisibilityState>) {
    if (!layoutKey) {
      setColumnVisibility(updater);
      return;
    }
    updateLayout((previous) => {
      const visible = Object.fromEntries(
        previous.hidden.map((id) => [id, false])
      );
      const next = typeof updater === 'function' ? updater(visible) : updater;
      return {
        ...previous,
        hidden: Object.entries(next)
          .filter(([, value]) => !value)
          .map(([id]) => id)
      };
    });
  }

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
      if (
        column.meta?.options ||
        column.meta?.variant === 'range' ||
        column.meta?.variant === 'dateRange'
      ) {
        acc[column.id ?? ''] = filterArrayParser.withOptions(queryStateOptions);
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
  const pendingFilterValues = React.useRef<typeof filterValues | null>(null);

  // Back/Forward is observable before the App Router finishes its render.
  // Invalidate the debounce at popstate time, not only after the new props commit.
  useIsomorphicLayoutEffect(() => {
    const invalidatePendingFilterNavigation = () => {
      filterNavigationVersion.current += 1;
      pendingLocalRouteSignatures.current = [];
      pendingLocalColumnFilterSignature.current = null;
      pendingFilterValues.current = null;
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
  const latestColumnFilters = React.useRef(columnFilters);

  const currentFilterSignature = columnFiltersSignature(initialColumnFilters);
  // Nuqs updates client state before the server component receives new props.
  // Overlay those live table keys so pending writes are reconciled immediately.
  const currentRouteQuery = routeQuery
    ? mergeTableStateIntoRouteQuery(
        routeQuery,
        filterValues,
        page,
        perPage,
        initialState?.pagination?.pageSize ?? 10,
        sorting
      )
    : null;
  const currentRouteSignature = currentRouteQuery
    ? routeQuerySignature(currentRouteQuery)
    : tableStateSignature(page, perPage, sorting, currentFilterSignature);
  function publishTableQuery(
    values: typeof filterValues,
    nextSorting?: ExtendedColumnSort<TData>[],
    nextPerPage = perPage
  ) {
    pendingFilterValues.current = null;

    const expectedFilters = Object.entries(values)
      .filter(([, value]) => value !== null)
      .map(([id, value]) => ({ id, value }));
    const expectedFilterSignature = columnFiltersSignature(expectedFilters);

    const expectedRouteSignature = currentRouteQuery
      ? routeQuerySignature(
          mergeTableStateIntoRouteQuery(
            currentRouteQuery,
            values,
            1,
            nextPerPage,
            initialState?.pagination?.pageSize ?? 10,
            nextSorting ?? sorting
          )
        )
      : tableStateSignature(
          1,
          nextPerPage,
          nextSorting ?? sorting,
          expectedFilterSignature
        );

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

    if (nextSorting) void setSorting(nextSorting);
    if (page !== 1) void setPage(1);
    if (nextPerPage !== perPage) void setPerPage(nextPerPage);
    if (expectedFilterSignature !== currentFilterSignature)
      void setFilterValues(values);
  }

  const debouncedSetFilterValues = useDebouncedCallback(
    (values: typeof filterValues, version: number) => {
      if (version === filterNavigationVersion.current)
        publishTableQuery(values);
    },
    debounceMs
  );

  function onPaginationChange(updaterOrValue: Updater<PaginationState>) {
    const next =
      typeof updaterOrValue === 'function'
        ? updaterOrValue(pagination)
        : updaterOrValue;
    if (
      next.pageIndex === pagination.pageIndex &&
      next.pageSize === pagination.pageSize
    )
      return;

    if (pendingFilterValues.current) {
      // The new filters reset the result set to page one and keep the selected
      // page size. Commit them before a pagination response can replace them.
      filterNavigationVersion.current += 1;
      publishTableQuery(
        pendingFilterValues.current,
        undefined,
        next.pageSize === pagination.pageSize ? perPage : next.pageSize
      );
      return;
    }

    if (next.pageIndex !== pagination.pageIndex)
      void setPage(next.pageIndex + 1);
    if (next.pageSize !== pagination.pageSize) void setPerPage(next.pageSize);
  }

  function onSortingChange(updaterOrValue: Updater<SortingState>) {
    const nextSorting =
      typeof updaterOrValue === 'function'
        ? updaterOrValue(sorting)
        : updaterOrValue;
    if (
      sorting.length === nextSorting.length &&
      sorting.every(
        ({ id, desc }, index) =>
          id === nextSorting[index].id && desc === nextSorting[index].desc
      )
    )
      return;

    // Commit any active filter draft with the new sorting and page. The older
    // timer would otherwise publish a query against the previous sort.
    filterNavigationVersion.current += 1;
    publishTableQuery(
      pendingFilterValues.current ?? filterValues,
      nextSorting as ExtendedColumnSort<TData>[]
    );
  }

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
      pendingFilterValues.current = null;
      filterNavigationVersion.current += 1;
      latestColumnFilters.current = initialColumnFilters;
      setColumnFilters(initialColumnFilters);
    }
  }, [currentRouteSignature, initialColumnFilters]);

  const onColumnFiltersChange = React.useCallback(
    (updaterOrValue: Updater<ColumnFiltersState>) => {
      if (enableAdvancedFilter) return;

      const next =
        typeof updaterOrValue === 'function'
          ? updaterOrValue(latestColumnFilters.current)
          : updaterOrValue;
      latestColumnFilters.current = next;
      setColumnFilters(next);

      pendingLocalColumnFilterSignature.current = columnFiltersSignature(next);

      // A debounce replaces the pending write. Include clears for every
      // registered filter so a later edit also commits earlier removals.
      const filterUpdates: Record<string, string | string[] | null> =
        Object.fromEntries(Object.keys(filterParsers).map((id) => [id, null]));
      for (const { id, value } of next) {
        if (Object.hasOwn(filterUpdates, id)) {
          filterUpdates[id] = value as string | string[];
        }
      }

      pendingFilterValues.current = filterUpdates;
      debouncedSetFilterValues(filterUpdates, filterNavigationVersion.current);
    },
    [debouncedSetFilterValues, filterParsers, enableAdvancedFilter]
  );

  const clientFeatures = React.useMemo(
    () => ({
      ...stockFeatures,
      filterFns,
      sortFns,
      facetedMinMaxValues: createFacetedMinMaxValues<StockFeatures, TData>(),
      facetedRowModel: createFacetedRowModel<StockFeatures, TData>(),
      filteredRowModel: createFilteredRowModel<StockFeatures, TData>(),
      sortedRowModel: createSortedRowModel<StockFeatures, TData>(),
      paginatedRowModel: createPaginatedRowModel<StockFeatures, TData>()
    }),
    []
  );
  const resolvedColumns = React.useMemo(
    (): ColumnDef<StockFeatures, TData, any>[] =>
      clientPagination
        ? columns.map((column) => {
            if (column.filterFn) return column;
            switch (column.meta?.variant) {
              case 'date':
              case 'dateRange':
                return { ...column, filterFn: calendarDayFilter };
              case 'range':
                return { ...column, filterFn: filterFns.inNumberRange };
            }
            if (column.meta?.options) {
              return {
                ...column,
                filterFn: (row, id, values: string[]) =>
                  values.includes(String(row.getValue(id)))
              };
            }
            return column;
          })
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
      columnVisibility: layoutKey
        ? Object.fromEntries(layout.hidden.map((id) => [id, false]))
        : columnVisibility,
      ...(layoutKey ? { columnSizing: layout.widths } : {}),
      ...(layoutKey || !enableColumnReordering
        ? { columnOrder: enableColumnReordering ? layout.order : [] }
        : {}),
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
    onColumnVisibilityChange: updateVisibility,
    ...(layoutKey ? { onColumnSizingChange: updateWidths } : {}),
    ...(layoutKey && enableColumnReordering
      ? { onColumnOrderChange: updateOrder }
      : {}),
    // Route filter writes reset the page when they commit. An eager reset from
    // a local row model can otherwise cancel the filter debounce.
    autoResetPageIndex: false,
    manualPagination: !clientPagination || !showPagination,
    manualSorting: !clientPagination,
    manualFiltering: !clientPagination
  });

  const clientPageCount =
    clientPagination && showPagination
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

  return { table, shallow, debounceMs, throttleMs, resetLayout };
}
