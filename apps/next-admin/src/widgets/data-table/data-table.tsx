import {
  type ReactTable,
  type RowData,
  type StockFeatures,
  flexRender
} from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import type * as React from 'react';

import { DataTablePagination } from './data-table-pagination';
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow
} from '@iu/StaticGrid';
import { ScrollArea, ScrollBar } from '@/shared/ui/shadcn/scroll-area';

interface DataTableProps<
  TData extends RowData = any
> extends React.ComponentProps<'div'> {
  table: ReactTable<StockFeatures, TData>;
  actionBar?: React.ReactNode;
  ariaLabel?: string;
  emptyMessage?: string;
  /** Replaces the count-based pagination, for lists paged by cursor. */
  pagination?: React.ReactNode;
}

export function DataTable<TData extends RowData = any>({
  table,
  actionBar,
  ariaLabel,
  emptyMessage,
  children,
  pagination
}: DataTableProps<TData>) {
  const t = useTranslations('data-table');
  return (
    <div className='flex flex-1 flex-col space-y-4'>
      {children}
      <div className='relative flex min-h-[400px] flex-1'>
        <div className='absolute inset-0 flex overflow-hidden rounded-lg border'>
          <ScrollArea className='h-full w-full'>
            <Table aria-label={ariaLabel}>
              <TableHeader className='bg-muted sticky top-0 z-10'>
                {table.getHeaderGroups().map((headerGroup) => (
                  <TableRow key={headerGroup.id}>
                    {headerGroup.headers.map((header) => (
                      <TableHead key={header.id} colSpan={header.colSpan}>
                        {header.isPlaceholder
                          ? null
                          : flexRender(
                              header.column.columnDef.header,
                              header.getContext()
                            )}
                      </TableHead>
                    ))}
                  </TableRow>
                ))}
              </TableHeader>
              <TableBody>
                {table.getRowModel().rows?.length ? (
                  table.getRowModel().rows.map((row) => (
                    <TableRow
                      key={row.id}
                      data-state={row.getIsSelected() && 'selected'}
                    >
                      {row.getVisibleCells().map((cell) => (
                        <TableCell key={cell.id}>
                          {flexRender(
                            cell.column.columnDef.cell,
                            cell.getContext()
                          )}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))
                ) : (
                  <TableRow>
                    <TableCell
                      colSpan={table.getAllColumns().length}
                      className='h-24 text-center'
                    >
                      {emptyMessage ?? t('empty')}
                    </TableCell>
                  </TableRow>
                )}
              </TableBody>
            </Table>
            <ScrollBar orientation='horizontal' />
          </ScrollArea>
        </div>
      </div>
      <div className='flex flex-col gap-2.5'>
        {pagination ?? <DataTablePagination table={table} />}
        {actionBar &&
          table.getFilteredSelectedRowModel().rows.length > 0 &&
          actionBar}
      </div>
    </div>
  );
}
