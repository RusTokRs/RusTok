'use client';

import type { PaginationState } from '@tanstack/react-table';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { AdminPaymentCollection } from '../../types';
import { columns } from './columns';

interface PaymentsTableProps {
  data: AdminPaymentCollection[];
  totalItems: number;
  serverPagination: PaginationState;
}

export function PaymentsTable({
  data,
  totalItems,
  serverPagination
}: PaymentsTableProps) {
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
