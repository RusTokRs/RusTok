'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { DataTableStatic } from '@/widgets/data-table';
import { listFormSubmissions } from '../api/forms';
import { SubmissionActions } from '../components/submission-actions';

/**
 * Form-submission inbox for the classic Next admin: the submissions collected by
 * builder/front-end forms, triaged through the same rustok-forms GraphQL state
 * machine (new → read → handled / spam) the Rust FFA admin uses.
 */
export default function FormsPage() {
  const { graphqlScope: opts } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!opts) throw new Error('Sign in to continue.');
    return listFormSubmissions({ page: 1, perPage: 50 }, opts);
  }, [opts]);
  const { result, reload } = useAdminQuery(load);
  if (result.status === 'loading')
    return <p role='status'>Loading submissions…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;
  const items = result.data;

  return (
    <section>
      <h1>Form submissions</h1>
      <DataTableStatic
        rows={items}
        getRowKey={(submission) => submission.id}
        ariaLabel='Form submissions'
        emptyState='No submissions yet.'
        columns={[
          {
            id: 'received',
            header: 'Received',
            cell: (submission) => submission.createdAt
          },
          {
            id: 'form',
            header: 'Form',
            cell: (submission) => submission.formId
          },
          {
            id: 'locale',
            header: 'Locale',
            cell: (submission) => submission.locale
          },
          {
            id: 'state',
            header: 'State',
            cell: (submission) => submission.state
          },
          {
            id: 'payload',
            header: 'Payload',
            cell: (submission) => (
              <code>{JSON.stringify(submission.payload)}</code>
            )
          },
          {
            id: 'actions',
            header: 'Actions',
            cell: (submission) => (
              <SubmissionActions
                opts={opts}
                onChanged={reload}
                submissionId={submission.id}
                state={submission.state}
              />
            )
          }
        ]}
      />
    </section>
  );
}
