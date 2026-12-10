'use client';

import type { PaginationState } from '@tanstack/react-table';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { AdminRefund } from '../../types';
import { columns } from './columns';

interface RefundsTableProps {
  data: AdminRefund[];
  totalItems: number;
  serverPagination: PaginationState;
}

export function RefundsTable({
  data,
  totalItems,
  serverPagination
}: RefundsTableProps) {
  return (
    <DataTableShell
      data={data}
      columns={columns}
      totalItems={totalItems}
      serverPagination={serverPagination}
      enableSorting={false}
      getRowId={(row) => row.id}
    />
  );
}
