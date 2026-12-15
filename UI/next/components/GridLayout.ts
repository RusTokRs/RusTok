"use client";

import * as React from "react";
import {
  getClampedColumnWidth,
  gridLayoutStorageKey,
  movableColumnIds,
  type GridLayout,
  type PinnedSide,
} from "@rustok/ui-grid";

export interface GridLayoutOptions {
  /** Stable identity including host, tenant and user when the table is user-specific. */
  layoutKey?: string;
  stickyHeader?: boolean;
  stickyStartColumn?: string;
  stickyEndColumn?: string;
}

export interface GridLayoutColumn {
  id: string;
  pinned?: PinnedSide | null;
  canHide?: boolean;
  width?: number;
  minWidth?: number;
  maxWidth?: number;
}

export function stickyEdge(
  column: string,
  start?: string,
  end?: string,
): "start" | "end" | undefined {
  if (column === start) return "start";
  if (column === end) return "end";
}

const emptyLayout: GridLayout = { order: [], hidden: [], widths: {} };

function storageLayout(value: unknown): GridLayout | undefined {
  if (!value || typeof value !== "object") return;
  const { order, hidden, widths } = value as Partial<GridLayout>;
  if (
    !Array.isArray(order) ||
    !Array.isArray(hidden) ||
    !widths ||
    typeof widths !== "object" ||
    Array.isArray(widths)
  )
    return;
  return { order, hidden, widths };
}

function normalizeLayout(
  layout: GridLayout,
  columns: readonly GridLayoutColumn[],
  defaultHidden: readonly string[],
): GridLayout {
  const known = new Map(columns.map((column) => [column.id, column]));
  const saved = new Set(layout.order.filter((id) => known.has(id)));
  const movable = new Set(movableColumnIds(columns));
  const savedOrder = [...saved].filter((id) => movable.has(id));
  let index = 0;
  const order = columns.map(({ id }) =>
    movable.has(id) && saved.has(id) ? (savedOrder[index++] ?? id) : id,
  );
  const hidden = [
    ...new Set([
      ...layout.hidden.filter((id) => known.get(id)?.canHide),
      ...defaultHidden.filter((id) => !saved.has(id) && known.get(id)?.canHide),
    ]),
  ];
  const widths: Array<[string, number]> = [];

  for (const [id, value] of Object.entries(layout.widths)) {
    const column = known.get(id);
    if (!column || typeof value !== "number" || !Number.isFinite(value))
      continue;
    widths.push([
      id,
      getClampedColumnWidth(
        layout.widths,
        id,
        column.width ?? 160,
        column.minWidth ?? 48,
        column.maxWidth ?? 1000,
      ),
    ]);
  }
  return { order, hidden, widths: Object.fromEntries(widths) };
}

/** Save only presentation preferences. The first server and hydration render use caller defaults. */
export function useGridLayout(
  layoutKey: string | undefined,
  columns: readonly GridLayoutColumn[],
  defaults: GridLayout = emptyLayout,
) {
  const key = layoutKey
    ? (gridLayoutStorageKey(layoutKey) ?? undefined)
    : undefined;
  const [stored, setStored] = React.useState<{
    key: string | undefined;
    layout: GridLayout;
  }>();
  const current = React.useRef<GridLayout>(defaults);
  const initialLayout = normalizeLayout(defaults, columns, defaults.hidden);
  const layout =
    stored && stored.key === key
      ? normalizeLayout(stored.layout, columns, defaults.hidden)
      : initialLayout;

  React.useEffect(() => {
    if (!key) return;
    try {
      const raw = window.localStorage.getItem(key);
      const layout = raw ? storageLayout(JSON.parse(raw)) : undefined;
      if (layout) setStored({ key, layout });
    } catch (error) {
      // A corrupt saved value or denied/quota-limited storage must leave the table usable.
      if (!(error instanceof SyntaxError || error instanceof DOMException))
        throw error;
    }
  }, [key]);

  React.useLayoutEffect(() => {
    current.current = layout;
  }, [layout]);

  function update(change: (previous: GridLayout) => GridLayout) {
    const next = normalizeLayout(change(current.current), columns, []);
    if (JSON.stringify(next) === JSON.stringify(current.current)) return;
    current.current = next;
    setStored({ key, layout: next });
    if (!key) return;
    try {
      window.localStorage.setItem(key, JSON.stringify(next));
    } catch (error) {
      // Keep the effective layout in memory if browser storage is unavailable.
      if (!(error instanceof DOMException)) throw error;
    }
  }

  const changed = JSON.stringify(layout) !== JSON.stringify(initialLayout);
  return {
    layout,
    update,
    reset: key && changed ? () => update(() => defaults) : undefined,
  };
}
