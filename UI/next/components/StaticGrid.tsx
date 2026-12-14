"use client";

import * as React from "react";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { useTranslations } from "@rustok/next-fluent/client";
import {
  ariaSortForColumn,
  emptySortState,
  applyColumnOrder,
  movableColumnIds,
  moveColumn,
  type PinnedSide,
} from "@rustok/ui-grid";
import { GripVertical, RotateCcw } from "lucide-react";

import { Button } from "@/shared/ui/shadcn/button";

type Column = { id: string; visible?: boolean; pinned?: PinnedSide | null };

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
) {
  const t = useTranslations("data-table");
  const columns = applyColumnOrder(definitions, order);
  const movable = movableColumnIds(columns);
  const changed = columns.some(
    (column, index) => column.id !== definitions[index].id,
  );
  const pointer = React.useRef<number | null>(null);
  const focus = React.useRef<HTMLElement | null>(null);
  const [target, setTarget] = React.useState<string>();

  React.useLayoutEffect(() => {
    // Drop stale TanStack overrides when a dynamic schema replaces a column.
    if (order.length && !changed) setOrder([]);
    focus.current?.focus();
    focus.current = null;
  }, [order, changed, setOrder]);

  function cancel() {
    pointer.current = null;
    setTarget(undefined);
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
          event.currentTarget.setPointerCapture(event.pointerId);
          pointer.current = event.pointerId;
        }}
        onPointerMove={(event) => {
          if (event.pointerId === pointer.current) setTarget(dropTarget(event));
        }}
        onPointerUp={(event) => {
          if (event.pointerId === pointer.current) move(id, dropTarget(event));
        }}
        onPointerCancel={(event) => {
          if (event.pointerId === pointer.current) cancel();
        }}
        onLostPointerCapture={(event) => {
          if (event.pointerId === pointer.current) cancel();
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

function Table({ className, ...props }: React.ComponentProps<"table">) {
  return (
    <div
      data-slot="table-container"
      // A horizontally scrollable table is unreachable by keyboard unless the scroll box itself is
      // focusable; `role='region'` is deliberately not set here because this element has no
      // accessible name — a named region is the caller's job (see `DataTableStatic`).
      className="focus-visible:ring-ring relative w-full overflow-x-auto focus-visible:ring-1 focus-visible:outline-none"
      tabIndex={0}
    >
      <table
        data-slot="table"
        className={cn("w-full caption-bottom text-sm", className)}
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

function TableHead({ className, ...props }: React.ComponentProps<"th">) {
  return (
    <th
      data-slot="table-head"
      // A header cell that does not say which column it heads is read as an orphan by a screen
      // reader; every table header in this app is a column header, so the default is `scope='col'`.
      scope="col"
      className={cn(
        "text-foreground h-10 px-2 text-left align-middle font-medium whitespace-nowrap [&:has([role=checkbox])]:pr-0 [&>[role=checkbox]]:translate-y-[2px]",
        className,
      )}
      {...props}
    />
  );
}

function TableCell({ className, ...props }: React.ComponentProps<"td">) {
  return (
    <td
      data-slot="table-cell"
      className={cn(
        "p-2 align-middle whitespace-nowrap [&:has([role=checkbox])]:pr-0 [&>[role=checkbox]]:translate-y-[2px]",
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
};

export interface DataTableStaticProps<T> {
  rows: T[];
  columns: DataTableStaticColumn<T>[];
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
}: DataTableStaticProps<T>) {
  const [order, setOrder] = React.useState<string[]>([]);
  const { columns, renderHandle, reset } = useColumnOrder(
    definitions,
    order,
    setOrder,
  );
  const isCompact = density === "compact";
  const sortState = sort ?? emptySortState();

  return (
    <div
      className={cn("rounded-md border", className)}
      role={ariaLabel ? "region" : undefined}
      aria-label={ariaLabel}
      aria-busy={isLoading || undefined}
    >
      <Table>
        <TableHeader>
          <TableRow>
            {columns.map((column) => {
              const isCurrentSort = sort?.columnId === column.id;
              const isSortable = Boolean(column.sortable && onSort);

              return (
                <TableHead
                  key={column.id}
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
                </TableHead>
              );
            })}
          </TableRow>
        </TableHeader>
        <TableBody>
          {isLoading ? (
            Array.from({ length: skeletonRows }, (_, index) => (
              <TableRow key={`skeleton-${index}`}>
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
          ) : rows.length === 0 ? (
            <TableRow>
              <TableCell
                // At least one, so a table with a header but no column definitions still has a cell
                // to hold the empty state instead of rendering a broken row.
                colSpan={Math.max(1, columns.length)}
                className={cn(
                  "text-muted-foreground text-center text-sm",
                  isCompact ? "py-4" : "py-8",
                )}
              >
                {emptyState ?? "No results."}
              </TableCell>
            </TableRow>
          ) : (
            rows.map((row, index) => {
              const details = renderRowDetails?.(row);
              return (
                <React.Fragment key={getRowKey ? getRowKey(row) : index}>
                  <TableRow className={rowClassName}>
                    {columns.map((column) => (
                      <TableCell
                        key={column.id}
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
                        colSpan={Math.max(1, columns.length)}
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
    </div>
  );
}
