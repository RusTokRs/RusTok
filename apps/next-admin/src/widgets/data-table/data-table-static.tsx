'use client';

import * as React from 'react';

import { Button } from '@/shared/ui/shadcn/button';
import { cn } from '@/shared/lib/utils';
import {
  DEFAULT_PAGE_SIZE,
  clampPage,
  dataTableRangeLabel as gridRangeLabel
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

/**
 * The one "Showing … of … rows" sentence every admin table writes.
 *
 * The math itself is not here: `dataTableRangeLabel` in `@rustok/ui-grid` clamps the page into the
 * real page count and resolves an out-of-range page size, so a table fed `page=99` by a hand-edited
 * URL reports the last window instead of "Showing 1961 to 20 of 20 rows". This function only adds the
 * leading word and the row noun the shared helper does not know about.
 */
export function dataTableRangeLabel({
  page,
  perPage = DEFAULT_PAGE_SIZE,
  total,
  noun
}: {
  page: number;
  perPage?: number;
  total: number;
  noun: string;
}): string {
  return `Showing ${gridRangeLabel(clampPage(page, total, perPage), perPage, total)} ${noun}`;
}

export function DataTablePaginationBar({
  page,
  pageCount,
  onPageChange,
  disabled,
  rangeLabel,
  ariaLabel,
  previousLabel = 'Previous',
  nextLabel = 'Next',
  className
}: DataTablePaginationBarProps) {
  const totalPages = Math.max(1, pageCount);
  return (
    <div
      className={cn(
        'text-muted-foreground mt-4 flex items-center justify-between text-xs',
        className
      )}
    >
      <span>{rangeLabel}</span>
      <div
        className='ml-auto flex items-center gap-1'
        role={ariaLabel ? 'navigation' : undefined}
        aria-label={ariaLabel}
      >
        <Button
          variant='outline'
          size='sm'
          className='h-8 text-xs'
          onClick={() => onPageChange(page - 1)}
          disabled={disabled || page <= 1}
        >
          {previousLabel}
        </Button>
        <span className='px-2 font-mono'>
          {page} / {totalPages}
        </span>
        <Button
          variant='outline'
          size='sm'
          className='h-8 text-xs'
          onClick={() => onPageChange(page + 1)}
          disabled={disabled || page >= totalPages}
        >
          {nextLabel}
        </Button>
      </div>
    </div>
  );
}
