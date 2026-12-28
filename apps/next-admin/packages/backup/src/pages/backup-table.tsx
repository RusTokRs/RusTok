'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import {
  DataTableStatic,
  type DataTableStaticColumn
} from '@/widgets/data-table/data-table-static';
import type { ArchiveSummary } from '../api/backup';

export function BackupTable({ records }: { records: ArchiveSummary[] }) {
  const t = useTranslations('backup');
  const columns: DataTableStaticColumn<ArchiveSummary>[] = [
    {
      id: 'digest',
      header: t('digest'),
      cell: (row) => (
        <span className='font-mono break-all'>{row.archiveSha256}</span>
      )
    },
    {
      id: 'registered',
      header: t('registered'),
      cell: (row) => row.registeredAt
    },
    { id: 'bytes', header: t('bytes'), cell: (row) => row.archiveBytes },
    { id: 'format', header: t('format'), cell: (row) => row.formatVersion },
    { id: 'postgres', header: t('postgres'), cell: (row) => row.postgresMajor },
    { id: 'modules', header: t('modules'), cell: (row) => row.moduleCount },
    { id: 'objects', header: t('objects'), cell: (row) => row.objectCount }
  ];
  return (
    <DataTableStatic
      rows={records}
      columns={columns}
      getRowKey={(row) => row.archiveSha256}
      emptyState={t('empty')}
      ariaLabel={t('title')}
    />
  );
}
