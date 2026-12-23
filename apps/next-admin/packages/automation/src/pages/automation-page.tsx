'use client';
import { useTranslations } from '@rustok/next-fluent/client';
import { useCallback } from 'react';
import Link from 'next/link';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { listWorkflows, listWorkflowTemplates } from '../api/workflows';
import { TemplateGallery } from '../components/template-gallery';

export default function AutomationPage({ templatesOnly = false }: { templatesOnly?: boolean }) {
  const t = useTranslations('automation');
  const { graphqlScope: opts, scope } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to view scenarios.');
    return Promise.allSettled([
      templatesOnly ? Promise.resolve([]) : listWorkflows(opts),
      listWorkflowTemplates(opts)
    ] as const);
  }, [opts, templatesOnly]);
  const { result } = useAdminQuery(load);
  if (result.status === 'loading') return <p role='status'>Loading…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts || !scope) return null;
  const [scenarios, templates] = result.data;
  return (
    <div className='space-y-6' key={scope.key}>
      {!templatesOnly && (scenarios.status === 'rejected' ? (
        <p role='alert'>Could not load scenarios.</p>
      ) : (
        <ul className='divide-border divide-y'>
          {scenarios.value.length === 0 && <li>{t('empty')}</li>}
          {scenarios.value.map((row) => (
            <li key={row.id} className='flex justify-between py-3'>
              <Link
                className='text-primary hover:underline'
                href={'/dashboard/automation/' + row.id}
              >
                {row.name}
              </Link>
              <span>{row.status}</span>
            </li>
          ))}
        </ul>
      ))}
      {templates.status === 'rejected' ? (
        <p role='alert'>Could not load templates.</p>
      ) : (
        <TemplateGallery templates={templates.value} opts={opts} />
      )}
    </div>
  );
}
