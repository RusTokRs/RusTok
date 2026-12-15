"use client";

import * as React from "react";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { useTranslations } from "@rustok/next-fluent/client";
import {
  ariaSortForColumn,
  createPagination,
  totalPages,
  emptySortState,
  applyColumnOrder,
  movableColumnIds,
  moveColumn,
  type PinnedSide,
} from "@rustok/ui-grid";
import { GripVertical, RotateCcw } from "lucide-react";

import { Button } from "@/shared/ui/shadcn/button";

import { GridPagination, type GridPaginationProps, type NumberedGridPagination } from "./GridPagination";
import { stickyEdge, useGridLayout, type GridLayoutOptions } from "./GridLayout";
import { GridResizeHandle } from "./GridResizeHandle";
import { GridBulkActions, GridSelectionCheckbox, useGridBulkSelection, type GridBulkOptions } from "./GridBulkActions";
import { useGridScroll } from "./GridScroll";

type Column = { id: string; visible?: boolean; pinned?: PinnedSide | null };

export function GridLayoutReset({ onReset }: { onReset?: () => void }) {
  const t = useTranslations("data-table");
  return onReset && (
    <Button type="button" variant="outline" size="sm" onClick={onReset}>
      {t("reset-layout")}
    </Button>
  );
}

function dropTarget(event: React.PointerEvent<HTMLElement>) {
  const handle = event.currentTarget;
  const cell = handle.ownerDocument
    .elementFromPoint(event.clientX, event.clientY)
    ?.closest("th");
  if (!cell || cell.parentElement !== handle.closest("tr")) return;
  const id = cell.querySelector<HTMLElement>("[data-column-handle]")?.dataset
    .columnHandle;
  return id === handle.dataset.columnHandle ? undefined : id;
}

/** Bind the same header interactions to static definitions and TanStack column state. */
export function useColumnOrder<T extends Column>(
  definitions: T[],
  order: string[],
  setOrder: (ids: string[]) => void,
  enabled = true,
) {
  const t = useTranslations("data-table");
  const columns = enabled ? applyColumnOrder(definitions, order) : definitions;
  const movable = enabled ? movableColumnIds(columns) : [];
  const changed = columns.some(
    (column, index) => column.id !== definitions[index].id,
  );
  const pointer = React.useRef<{
    id: number;
    handle: HTMLElement;
  } | null>(null);
  const focus = React.useRef<HTMLElement | null>(null);
  const [target, setTarget] = React.useState<string>();

  React.useLayoutEffect(() => {
    // A removed grip can lose capture after React detaches its event handlers.
    if (!enabled || (pointer.current && !pointer.current.handle.isConnected)) {
      pointer.current = null;
      setTarget(undefined);
    } else if (target !== undefined && !movable.includes(target)) {
      setTarget(undefined);
    }
  });

  React.useLayoutEffect(() => {
    // Disabling reordering or replacing the columns clears the old order.
    if (order.length && (!enabled || (!changed &&
      order.some((id, index) => id !== definitions[index]?.id)))) setOrder([]);
    if (enabled) focus.current?.focus();
    focus.current = null;
  }, [enabled, order, changed, setOrder, definitions]);

  function cancel() {
    pointer.current = null;
    setTarget(undefined);
  }

  function ownsPointer(event: React.PointerEvent<HTMLElement>) {
    return pointer.current?.id === event.pointerId &&
      pointer.current.handle === event.currentTarget;
  }

  function move(source: string, destination?: string, handle?: HTMLElement) {
    cancel();
    if (destination === undefined) return;
    const next = moveColumn(columns, source, destination);
    if (next) {
      focus.current = handle ?? null;
      setOrder(next);
    }
  }

  function renderHandle(id: string, title: unknown) {
    const index = movable.indexOf(id);
    if (index < 0 || movable.length < 2) return null;
    const label = t("move-column", {
      column: typeof title === "string" && title.trim() ? title : id,
    });
    return (
      <span
        role="slider"
        tabIndex={0}
        data-column-handle={id}
        data-drop-target={target === id || undefined}
        aria-valuemin={1}
        aria-valuemax={movable.length}
        aria-valuenow={index + 1}
        aria-label={label}
        title={label}
        className="text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:ring-ring data-[drop-target]:bg-primary/15 data-[drop-target]:text-primary mr-1 -ml-1 inline-flex size-6 shrink-0 cursor-grab touch-none items-center justify-center rounded align-middle select-none focus-visible:ring-2 active:cursor-grabbing"
        onKeyDown={(event) => {
          let destination;
          switch (event.key) {
            case "ArrowLeft":
            case "ArrowDown":
              destination = movable[index - 1];
              break;
            case "ArrowRight":
            case "ArrowUp":
              destination = movable[index + 1];
              break;
            case "Home":
              destination = movable[0];
              break;
            case "End":
              destination = movable.at(-1);
              break;
            case "Escape":
              cancel();
              return;
            default:
              return;
          }
          event.preventDefault();
          event.stopPropagation();
          move(id, destination, event.currentTarget);
        }}
        onPointerDown={(event) => {
          if (
            !event.isPrimary ||
            event.button !== 0 ||
            pointer.current !== null
          )
            return;
          const handle = event.currentTarget;
          try {
            handle.setPointerCapture(event.pointerId);
          } catch (error) {
            // The pointer can end before capture is established.
            if (!(error instanceof DOMException && error.name === "NotFoundError")) {
              throw error;
            }
            return;
          }
          if (handle.hasPointerCapture(event.pointerId)) {
            pointer.current = { id: event.pointerId, handle };
          }
        }}
        onPointerMove={(event) => {
          if (ownsPointer(event)) setTarget(dropTarget(event));
        }}
        onPointerUp={(event) => {
          if (ownsPointer(event)) move(id, dropTarget(event));
        }}
        onPointerCancel={(event) => {
          if (ownsPointer(event)) cancel();
        }}
        onLostPointerCapture={(event) => {
          if (ownsPointer(event)) cancel();
        }}
      >
        <GripVertical aria-hidden className="size-4" />
      </span>
    );
  }

  const reset = changed ? (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      className="ml-auto flex text-xs"
      onClick={() => {
        cancel();
        setOrder([]);
      }}
    >
      <RotateCcw aria-hidden />
      {t("reset-column-order")}
    </Button>
  ) : null;

  return { columns, renderHandle, reset };
}

function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

function Table({
  className,
  scrollClassName,
  stickyLayout,
  viewportRef,
  onViewportScroll,
  ...props
}: React.ComponentProps<"table"> & {
  scrollClassName?: string;
  stickyLayout?: boolean;
  viewportRef?: React.Ref<HTMLDivElement>;
  onViewportScroll?: React.UIEventHandler<HTMLDivElement>;
}) {
  return (
    <div
      data-slot="table-container"
      ref={viewportRef}
      onScroll={onViewportScroll}
      // A horizontally scrollable table is unreachable by keyboard unless the scroll box itself is
      // focusable; `role='region'` is deliberately not set here because this element has no
      // accessible name — a named region is the caller's job (see `DataTableStatic`).
      className={cn("focus-visible:ring-ring relative w-full overflow-x-auto focus-visible:ring-1 focus-visible:outline-none", scrollClassName)}
      tabIndex={0}
    >
      <table
        data-slot="table"
        className={cn(
          "w-full caption-bottom text-sm",
          stickyLayout && "border-separate border-spacing-0 [&_thead_th]:border-b [&_tbody_tr:not(:last-child)>td]:border-b",
          className,
        )}
        {...props}
      />
    </div>
  );
}

function TableHeader({ className, ...props }: React.ComponentProps<"thead">) {
  return (
    <thead
      data-slot="table-header"
      className={cn("[&_tr]:border-b", className)}
      {...props}
    />
  );
}

function TableBody({ className, ...props }: React.ComponentProps<"tbody">) {
  return (
    <tbody
      data-slot="table-body"
      className={cn("[&_tr:last-child]:border-0", className)}
      {...props}
    />
  );
}

function TableRow({ className, ...props }: React.ComponentProps<"tr">) {
  return (
    <tr
      data-slot="table-row"
      className={cn(
        "hover:bg-muted/50 data-[state=selected]:bg-muted border-b transition-colors",
        className,
      )}
      {...props}
    />
  );
}

function TableHead({
  className,
  edge,
  ...props
}: React.ComponentProps<"th"> & { edge?: 'start' | 'end' }) {
  return (
    <th
      data-slot="table-head"
      data-sticky-edge={edge}
      // A header cell that does not say which column it heads is read as an orphan by a screen
      // reader; every table header in this app is a column header, so the default is `scope='col'`.
      scope="col"
      className={cn(
        "relative data-[sticky-edge]:sticky data-[sticky-edge]:z-20 data-[sticky-edge]:bg-muted data-[sticky-edge=start]:start-0 data-[sticky-edge=end]:end-0 text-foreground h-10 px-2 text-left align-middle font-medium whitespace-nowrap [&:has([role=checkbox])]:pr-0 [&>[role=checkbox]]:translate-y-[2px]",
        className,
      )}
      {...props}
    />
  );
}

function TableCell({
  className,
  edge,
  ...props
}: React.ComponentProps<"td"> & { edge?: 'start' | 'end' }) {
  return (
    <td
      data-slot="table-cell"
      data-sticky-edge={edge}
      className={cn(
        "data-[sticky-edge]:sticky data-[sticky-edge]:z-10 data-[sticky-edge]:bg-card data-[sticky-edge=start]:start-0 data-[sticky-edge=end]:end-0 p-2 align-middle whitespace-nowrap [&:has([role=checkbox])]:pr-0 [&>[role=checkbox]]:translate-y-[2px]",
        className,
      )}
      {...props}
    />
  );
}

export { Table, TableHeader, TableBody, TableHead, TableRow, TableCell };

/** Shared presentation for already loaded rows in Next Admin and the storefront. */
export type DataTableStaticColumn<T> = {
  /** Stable key of the column; also used for the header and cell keys. */
  id: string;
  header: React.ReactNode;
  headerClassName?: string;
  cellClassName?: string;
  cell: (row: T) => React.ReactNode;
  /** Enables clicking this header to trigger `onSort`. */
  sortable?: boolean;
  width?: number;
  minWidth?: number;
  maxWidth?: number;
  visible?: boolean;
  hideable?: boolean;
  resizable?: boolean;
};

export interface DataTableStaticProps<T> extends GridLayoutOptions {
  /** The full row set for local paging, or the owner page for paged/cursor controls. */
  pagination?: Exclude<GridPaginationProps, { mode: "infinite" }> | {
    mode: "local";
    pageSize?: number;
    pageSizeOptions?: readonly number[];
    allowInfiniteScroll?: boolean;
    /** Identity of the current collection or filter scope. */
    scopeKey?: string;
  };
  /** Selectable result set. Local mode requires all filtered rows and a stable getRowKey. */
  bulk?: GridBulkOptions<T>;
  rows: T[];
  columns: DataTableStaticColumn<T>[];
  /** Allow operators to reorder columns. Defaults to true. */
  enableColumnReordering?: boolean;
  /** React key for a row; defaults to the row index, which is only safe for static lists. */
  getRowKey?: (row: T) => React.Key;
  /** Rendered across the full table width when there are no rows. */
  emptyState?: React.ReactNode;
  /** Renders skeleton cells instead of rows. */
  isLoading?: boolean;
  skeletonRows?: number;
  /** Wrapper class names; the bordered surface is the default. */
  className?: string;
  /** Classes applied to each data row. */
  rowClassName?: string;
  /** Expanded details shown across the columns immediately below the row. */
  renderRowDetails?: (row: T) => React.ReactNode;
  /** Active sort state: columnId and asc/desc direction. */
  sort?: { columnId: string; direction: "asc" | "desc" } | null;
  /** Callback invoked when a sortable column header is clicked. */
  onSort?: (columnId: string) => void;
  /** Controls table row padding density. Defaults to 'default'. */
  density?: "default" | "compact";
  /**
   * Accessible name of the scrollable table region. Set it on tables whose columns do not announce
   * themselves (a wide, horizontally scrolled table is otherwise impossible to orient in).
   */
  ariaLabel?: string;
}

export function DataTableStatic<T>({
  rows,
  columns: definitions,
  enableColumnReordering = true,
  getRowKey,
  emptyState,
  isLoading,
  skeletonRows = 5,
  className,
  rowClassName,
  renderRowDetails,
  sort,
  onSort,
  density = "default",
  ariaLabel,
  pagination,
  bulk: bulkOptions,
  layoutKey,
  stickyHeader,
  stickyStartColumn,
  stickyEndColumn,
}: DataTableStaticProps<T>) {
  const t = useTranslations("data-table");
  const saveLayout = !!layoutKey;
  const { layout, update, reset: resetLayout } = useGridLayout(layoutKey,
    definitions.map((column) => ({
      ...column,
      canHide: column.hideable !== false,
    })),
    { order: [], hidden: definitions.filter((column) => column.visible === false).map((column) => column.id), widths: {} },
  );
  const { columns: ordered, renderHandle, reset } = useColumnOrder(
    definitions.map((column) => ({
      ...column,
      visible: !layout.hidden.includes(column.id) &&
        (column.hideable !== false || column.visible !== false),
    })),
    layout.order,
    (order) => update((previous) => ({ ...previous, order })),
    enableColumnReordering,
  );
  const columns = ordered.filter((column) => column.visible);
  const edge = (id: string) => stickyEdge(id, stickyStartColumn, stickyEndColumn);
  const [localPage, setLocalPage] = React.useState(1);
  const [localSize, setLocalSize] = React.useState<number>();
  const local = pagination?.mode === 'local' ? pagination : undefined;
  const localState = createPagination(localPage, localSize ?? local?.pageSize, rows.length);
  const scroll = useGridScroll({
    enabled: !!(local?.allowInfiniteScroll && getRowKey),
    disabled: isLoading,
    pagination: localState,
    scopeKey: JSON.stringify([local?.scopeKey, sort]),
    onPageChange: setLocalPage,
  });
  const visibleRows = local ? rows.slice(scroll.start, scroll.end) : rows;
  const offset = local ? scroll.start : 0;
  const rangeLabel = t("range", {
    from: scroll.end === 0 ? 0 : scroll.start + 1,
    to: scroll.end,
    total: localState.total,
  });
  const numberedPager = {
    mode: "paged",
    page: localState.page,
    pageCount: totalPages(localState),
    pageSize: localState.pageSize,
    pageSizeOptions: local?.pageSizeOptions,
    rangeLabel,
    disabled: isLoading,
    onPageChange: setLocalPage,
    onModeChange: scroll.onModeChange,
    onPageSizeChange: (size) => {
      setLocalSize(size);
      setLocalPage(1);
    }
  } satisfies NumberedGridPagination;
  let pager: GridPaginationProps | undefined;
  if (pagination?.mode !== "local") {
    pager = pagination;
  } else if (scroll.active && scroll.onModeChange) {
    pager = {
      mode: "infinite",
      rangeLabel,
      disabled: isLoading,
      onModeChange: scroll.onModeChange,
      onLoadPrevious: scroll.onLoadPrevious,
      onLoadMore: scroll.onLoadMore,
    };
  } else {
    pager = numberedPager;
  }

  const bulk = useGridBulkSelection(
    bulkOptions?.mode === "local" && pagination && pagination.mode !== "local" ? undefined : bulkOptions,
    visibleRows, rows, getRowKey, columns.map((column) => column.id),
  );
  const colSpan = Math.max(1, columns.length + (bulk ? 1 : 0));

  const effectivePage = local ? localState.page : undefined;
  React.useEffect(() => {
    if (effectivePage !== undefined && effectivePage !== localPage) setLocalPage(effectivePage);
  }, [effectivePage, localPage]);
  const isCompact = density === "compact";
  const sortState = sort ?? emptySortState();

  return (
    <div
      className={cn("rounded-md border", className)}
      role={ariaLabel ? "region" : undefined}
      aria-label={ariaLabel}
      aria-busy={isLoading || undefined}
    >
      {saveLayout && definitions.some((column) => column.hideable !== false) && (
        <details className="p-2 text-sm">
          <summary className="cursor-pointer">{t("toggle-columns")}</summary>
          <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
            {definitions.filter((column) => column.hideable !== false).map((column) => {
              const hidden = layout.hidden.includes(column.id);
              return (
                <label key={column.id} className="flex items-center gap-1.5">
                  <input type="checkbox" checked={!hidden} onChange={() =>
                    update((previous) => ({ ...previous, hidden: hidden
                      ? previous.hidden.filter((id) => id !== column.id)
                      : [...previous.hidden, column.id] }))
                  } />
                  {typeof column.header === "string" ? column.header : column.id}
                </label>
              );
            })}
          </div>
        </details>
      )}
      {bulk && <GridBulkActions model={bulk} />}
      <GridLayoutReset onReset={resetLayout} />
      <Table
        stickyLayout={!!(stickyHeader || stickyStartColumn || stickyEndColumn)}
        viewportRef={scroll.viewportRef}
        onViewportScroll={scroll.active ? scroll.onScroll : undefined}
        scrollClassName={cn(
          (stickyHeader || scroll.active) && "max-h-[65vh] overflow-auto",
          scroll.active && "[overflow-anchor:none]",
        )}
      >
        {(saveLayout || columns.some((column) => column.width !== undefined)) && (
          <colgroup>
            {bulk && <col width={40} />}
            {columns.map((column) => (
              <col key={column.id} width={layout.widths[column.id] ?? column.width} />
            ))}
          </colgroup>
        )}
        <TableHeader className={stickyHeader ? "sticky top-0 z-30 bg-muted" : undefined}>
          <TableRow>
            {bulk && <TableHead>
              <GridSelectionCheckbox label={t("select-page")} checked={bulk.pageSelected}
                mixed={bulk.pagePartlySelected} disabled={!bulk.canSelectPage}
                onChange={bulk.togglePage} />
            </TableHead>}
            {columns.map((column) => {
              const isCurrentSort = sort?.columnId === column.id;
              const isSortable = Boolean(column.sortable && onSort);

              return (
                <TableHead
                  key={column.id}
                  edge={edge(column.id)}
                  // `aria-sort` is the machine-readable counterpart of the arrow glyph: it reports
                  // the direction even on a column whose header only carries text.
                  aria-sort={
                    isSortable
                      ? ariaSortForColumn(sortState, column.id)
                      : undefined
                  }
                  className={cn(
                    "has-[[data-drop-target]]:bg-primary/15",
                    isCompact && "h-8 px-2.5 py-1 text-xs",
                    column.headerClassName,
                  )}
                >
                  {renderHandle(column.id, column.header)}
                  {isSortable ? (
                    <button
                      type="button"
                      onClick={() => onSort?.(column.id)}
                      className="text-muted-foreground hover:text-foreground focus:ring-ring -ml-1 inline-flex items-center gap-1 rounded px-1 py-0.5 text-xs font-medium transition-colors focus:ring-1 focus:outline-none"
                    >
                      <span>{column.header}</span>
                      {isCurrentSort ? (
                        sort?.direction === "desc" ? (
                          <span aria-hidden="true">▾</span>
                        ) : (
                          <span aria-hidden="true">▴</span>
                        )
                      ) : (
                        <span aria-hidden="true" className="opacity-40">
                          ↕
                        </span>
                      )}
                    </button>
                  ) : (
                    column.header
                  )}
                  {(column.resizable ?? saveLayout) && (
                    <GridResizeHandle
                      title={typeof column.header === "string" ? column.header : column.id}
                      width={layout.widths[column.id] ?? column.width ?? 160}
                      min={column.minWidth ?? 48}
                      max={column.maxWidth ?? 1000}
                      onResize={(width) => update((previous) => ({
                        ...previous,
                        widths: { ...previous.widths, [column.id]: width },
                      }))}
                    />
                  )}
                </TableHead>
              );
            })}
          </TableRow>
        </TableHeader>
        <TableBody>
          {isLoading ? (
            Array.from({ length: skeletonRows }, (_, index) => (
              <TableRow key={`skeleton-${index}`}>
                {bulk && <TableCell />}
                {columns.map((column) => (
                  <TableCell
                    key={column.id}
                    className={isCompact ? "px-2.5 py-1.5" : undefined}
                  >
                    <div
                      data-slot="skeleton"
                      className={cn(
                        "bg-accent w-full animate-pulse rounded-md",
                        isCompact ? "h-3.5" : "h-4",
                      )}
                    />
                  </TableCell>
                ))}
              </TableRow>
            ))
          ) : visibleRows.length === 0 ? (
            <TableRow>
              <TableCell
                // At least one, so a table with a header but no column definitions still has a cell
                // to hold the empty state instead of rendering a broken row.
                colSpan={colSpan}
                className={cn(
                  "text-muted-foreground text-center text-sm",
                  isCompact ? "py-4" : "py-8",
                )}
              >
                {emptyState ?? t("empty")}
              </TableCell>
            </TableRow>
          ) : (
            visibleRows.map((row, index) => {
              const details = renderRowDetails?.(row);
              const id = bulk?.idOf(row);
              const selected = id !== undefined && bulk?.isSelected(id);
              return (
                <React.Fragment key={getRowKey ? getRowKey(row) : offset + index}>
                  <TableRow
                    className={rowClassName}
                    data-state={selected ? "selected" : undefined}
                    data-grid-scroll-row={scroll.active ? offset + index : undefined}
                  >
                    {bulk && id !== undefined && <TableCell>
                      <GridSelectionCheckbox label={t("select-row")} checked={!!selected}
                        onChange={() => bulk.toggleRow(id)} />
                    </TableCell>}
                    {columns.map((column) => (
                      <TableCell
                        key={column.id}
                        edge={edge(column.id)}
                        className={cn(
                          isCompact && "px-2.5 py-1.5",
                          column.cellClassName,
                        )}
                      >
                        {column.cell(row)}
                      </TableCell>
                    ))}
                  </TableRow>
                  {details != null && details !== false && (
                    <TableRow className="bg-muted/20">
                      <TableCell
                        colSpan={colSpan}
                        className="p-4"
                      >
                        {details}
                      </TableCell>
                    </TableRow>
                  )}
                </React.Fragment>
              );
            })
          )}
        </TableBody>
      </Table>
      {reset}
      {pager && <GridPagination {...pager} disabled={pager.disabled || isLoading} />}
    </div>
  );
}
