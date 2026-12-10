'use client';

import type { PaginationState } from '@tanstack/react-table';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { AdminFulfillment } from '../../types';
import { columns } from './columns';

interface FulfillmentsTableProps {
  data: AdminFulfillment[];
  totalItems: number;
  serverPagination: PaginationState;
}

export function FulfillmentsTable({
  data,
  totalItems,
  serverPagination
}: FulfillmentsTableProps) {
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
