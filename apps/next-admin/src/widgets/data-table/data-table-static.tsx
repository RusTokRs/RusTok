'use client';

import * as React from 'react';

import { GridPagination } from '@iu/GridPagination';
import { cn } from '@/shared/lib/utils';
import {
  DEFAULT_PAGE_SIZE,
  createPagination,
  fromIndex,
  toIndex
} from '@rustok/ui-grid';

export { DataTableStatic } from '@iu/StaticGrid';
export type {
  DataTableStaticColumn,
  DataTableStaticProps
} from '@iu/StaticGrid';

/** The standard empty state: an icon above one line of copy. */
export function DataTableEmptyState({
  icon,
  message
}: {
  icon?: React.ReactNode;
  message: React.ReactNode;
}) {
  return (
    <div className='flex flex-col items-center justify-center gap-1.5'>
      {icon ? (
        <span className='text-muted-foreground/50 [&_svg]:h-8 [&_svg]:w-8'>
          {icon}
        </span>
      ) : null}
      <p>{message}</p>
    </div>
  );
}

/**
 * The one pagination bar for tables that paginate outside the route.
 *
 * Server-paginated tables used to lay out "Previous / page x of y / Next" themselves — and the
 * commerce templates only drew the two buttons, without saying which page was shown. This bar keeps
 * the layout in one place and takes an optional range label for tables that report their window.
 */
export interface DataTablePaginationBarProps {
  /** 1-based page currently shown. */
  page: number;
  /** Total pages; at least 1, so a bar can render for a single page of results. */
  pageCount: number;
  onPageChange: (page: number) => void;
  disabled?: boolean;
  /** Left-hand copy, e.g. "Showing 1–20 of 137 orders"; built with `dataTableRangeLabel`. */
  rangeLabel?: React.ReactNode;
  ariaLabel?: string;
  previousLabel?: string;
  nextLabel?: string;
  className?: string;
}

// The caller supplies localized wording, including any domain-specific noun.
export function dataTableRangeLabel({
  page,
  perPage = DEFAULT_PAGE_SIZE,
  total,
  format
}: {
  page: number;
  perPage?: number;
  total: number;
  format: (range: { from: number; to: number; total: number }) => string;
}): string {
  const state = createPagination(page, perPage, total);
  return format({
    from: fromIndex(state),
    to: toIndex(state),
    total: state.total
  });
}

export function DataTablePaginationBar(props: DataTablePaginationBarProps) {
  return <GridPagination mode='paged' {...props} />;
}
