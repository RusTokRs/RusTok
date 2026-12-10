'use client';

import type { PaginationState } from '@tanstack/react-table';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { OrderListItem } from '../../types';
import { columns } from './columns';

interface OrdersTableProps {
  data: OrderListItem[];
  totalItems: number;
  serverPagination: PaginationState;
}

export function OrdersTable({
  data,
  totalItems,
  serverPagination
}: OrdersTableProps) {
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
