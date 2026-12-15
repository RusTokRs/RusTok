"use client";

import * as React from "react";
import {
  calculateOffset,
  toIndex,
  totalPages,
  type GridPagination,
  type PaginationMode,
} from "@rustok/ui-grid";

const preloadDistance = 80;
const useBrowserLayoutEffect =
  typeof window === "undefined" ? React.useEffect : React.useLayoutEffect;

function firstVisibleRow(viewport: HTMLDivElement) {
  const visibleTop = Math.max(
    viewport.getBoundingClientRect().top,
    viewport.querySelector(":scope > table > thead")?.getBoundingClientRect()
      .bottom ?? 0,
  );
  for (const row of viewport.querySelectorAll<HTMLTableRowElement>(
    ":scope > table > tbody > [data-grid-scroll-row]",
  )) {
    if (row.getBoundingClientRect().bottom > visibleTop) return row;
  }
}

/**
 * Expand a contiguous window of a complete local result around the current page.
 * Automatic extensions do not write page URLs.
 */
export function useGridScroll({
  enabled,
  disabled = false,
  pagination,
  scopeKey,
  onPageChange,
}: {
  enabled: boolean;
  disabled?: boolean;
  pagination: GridPagination;
  scopeKey?: string;
  onPageChange: (page: number) => void;
}) {
  const { page, pageSize, total } = pagination;
  const pageCount = totalPages(pagination);
  const key = JSON.stringify([scopeKey, page, pageSize, total]);
  const [range, setRange] = React.useState<{
    key: string;
    first: number;
    last: number;
  }>();
  const active = enabled && range !== undefined;
  const first = active && range.key === key ? range.first : page;
  const last = active && range.key === key ? range.last : page;
  const start = calculateOffset(first, pageSize);
  const end = toIndex(last, pageSize, total);
  const viewportRef = React.useRef<HTMLDivElement>(null);
  const lastTop = React.useRef(0);
  const previousKey = React.useRef(key);
  const extending = React.useRef(false);
  const anchor = React.useRef<{
    row: HTMLTableRowElement;
    top: number;
  } | null>(null);

  useBrowserLayoutEffect(() => {
    const viewport = viewportRef.current;
    const changed = active && previousKey.current !== key;
    if (changed) setRange({ key, first: page, last: page });
    if (viewport) {
      if (changed) {
        viewport.scrollTop = 0;
      } else if (active && anchor.current?.row.isConnected) {
        const { row, top } = anchor.current;
        viewport.scrollTop += row.getBoundingClientRect().top - top;
      }
      lastTop.current = viewport.scrollTop;
    }
    previousKey.current = key;
    anchor.current = null;
    extending.current = false;
  }, [active, first, key, last, page]);

  function extend(direction: "previous" | "next") {
    if (!active || disabled || extending.current) return;
    if (direction === "previous" && first <= 1) return;
    if (direction === "next" && last >= pageCount) return;

    if (direction === "previous" && viewportRef.current) {
      const row = firstVisibleRow(viewportRef.current);
      if (row) anchor.current = { row, top: row.getBoundingClientRect().top };
    }
    extending.current = true;
    setRange({
      key,
      first: direction === "previous" ? first - 1 : first,
      last: direction === "next" ? last + 1 : last,
    });
  }

  React.useEffect(() => {
    const viewport = viewportRef.current;
    if (
      !active ||
      disabled ||
      !viewport?.clientHeight ||
      (first === 1 && last === pageCount)
    )
      return;
    // Fill a short viewport so the user can scroll even with a small page size.
    const frame = window.requestAnimationFrame(() => {
      if (first === page && first > 1) {
        // Give a user arriving midway something to scroll up to immediately.
        extend("previous");
      } else if (viewport.scrollHeight <= viewport.clientHeight) {
        extend(last < pageCount ? "next" : "previous");
      }
    });
    return () => window.cancelAnimationFrame(frame);
  });

  function onScroll(event: React.UIEvent<HTMLDivElement>) {
    const viewport = event.currentTarget;
    const previousTop = lastTop.current;
    const top = viewport.scrollTop;
    lastTop.current = top;
    if (top < previousTop && top <= preloadDistance) {
      extend("previous");
    } else if (
      top > previousTop &&
      viewport.scrollHeight - viewport.clientHeight - top <= preloadDistance
    ) {
      extend("next");
    }
  }

  function onModeChange(mode: PaginationMode) {
    if (mode === "infinite") {
      setRange({ key, first: page, last: page });
      return;
    }
    const viewport = viewportRef.current;
    const row = viewport && firstVisibleRow(viewport);
    const index = row ? Number(row.dataset.gridScrollRow) : start;
    const targetPage = Math.floor(index / pageSize) + 1;
    setRange(undefined);
    if (viewport) viewport.scrollTop = 0;
    if (targetPage !== page) onPageChange(targetPage);
  }

  return {
    active,
    start,
    end,
    viewportRef,
    onScroll,
    onModeChange: enabled ? onModeChange : undefined,
    onLoadPrevious: first > 1 ? () => extend("previous") : undefined,
    onLoadMore: last < pageCount ? () => extend("next") : undefined,
  };
}
