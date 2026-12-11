'use client';

import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { User } from '@/entities/user';
import { useMemo } from 'react';
import { createColumns } from './columns';

interface UsersTableProps {
  data: User[];
  totalItems: number;
  onRoleAssigned: () => void;
}

export function UsersTable({ data, totalItems, onRoleAssigned }: UsersTableProps) {
  const columns = useMemo(() => createColumns(onRoleAssigned), [onRoleAssigned]);
  return (
    <DataTableShell
      data={data}
      getRowId={(user) => user.id}
      enableSorting={false}
      columns={columns}
      totalItems={totalItems}
      defaultPageSize={12}
    />
  );
}
