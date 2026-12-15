'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { DataTableShell } from '@/widgets/data-table/data-table-shell';
import type { WorkflowSummary } from '../../api/workflows';
import { columns } from './columns';

interface WorkflowsTableProps {
  data: WorkflowSummary[];
  layoutKey: string;
}

export function WorkflowsTable({ data, layoutKey }: WorkflowsTableProps) {
  const t = useTranslations('workflow');
  return (
    <DataTableShell
      clientPagination
      allowInfiniteScroll
      layoutKey={layoutKey}
      stickyHeader
      stickyStartColumn='name'
      stickyEndColumn='actions'
      bulk={{
        mode: 'local',
        filterKey: layoutKey,
        csv: {
          filename: 'workflows.csv',
          columns: [
            {
              id: 'name',
              header: t('name'),
              value: (workflow) => workflow.name
            },
            {
              id: 'status',
              header: t('status'),
              value: (workflow) => workflow.status
            },
            {
              id: 'failureCount',
              header: t('failures'),
              value: (workflow) => String(workflow.failureCount)
            },
            {
              id: 'updatedAt',
              header: t('updated-at'),
              value: (workflow) => workflow.updatedAt
            }
          ]
        }
      }}
      getRowId={(workflow) => workflow.id}
      data={data}
      columns={columns}
      defaultPageSize={10}
      debounceMs={300}
    />
  );
}
