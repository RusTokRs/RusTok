import type { ReactTable, RowData, StockFeatures } from '@tanstack/react-table';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  createPagination,
  fromIndex,
  toIndex,
  type PaginationMode
} from '@rustok/ui-grid';

import { GridPagination } from '@iu/GridPagination';

interface DataTablePaginationProps<TData extends RowData> {
  table: ReactTable<StockFeatures, TData>;
  pageSizeOptions?: number[];
  onModeChange?: (mode: PaginationMode) => void;
}

export function DataTablePagination<TData extends RowData>({
  table,
  pageSizeOptions,
  onModeChange
}: DataTablePaginationProps<TData>) {
  const t = useTranslations('data-table');
  const { pageIndex, pageSize } = table.state.pagination;
  const selected = table.getFilteredSelectedRowModel().rows.length;
  const total = table.getRowCount();
  const pageWindow = createPagination(pageIndex + 1, pageSize, total);
  return (
    <GridPagination
      mode='paged'
      page={pageIndex + 1}
      pageCount={table.getPageCount()}
      onPageChange={(page) => table.setPageIndex(page - 1)}
      onModeChange={onModeChange}
      pageSize={pageSize}
      pageSizeOptions={pageSizeOptions}
      onPageSizeChange={(size) =>
        table.setPagination({ pageIndex: 0, pageSize: size })
      }
      rangeLabel={
        selected > 0
          ? t('selection', { selected, total })
          : t('range', {
              from: fromIndex(pageWindow),
              to: toIndex(pageWindow),
              total
            })
      }
    />
  );
}

/** Server-provided pages without a row total or a selectable page size. */
export function DataTableCursorPagination({
  onPrevious,
  onNext
}: {
  onPrevious?: () => void;
  onNext?: () => void;
}) {
  return (
    <GridPagination
      mode='cursor'
      className='justify-end'
      onPrevious={onPrevious}
      onNext={onNext}
    />
  );
}
