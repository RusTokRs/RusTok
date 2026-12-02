'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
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
  if (result.status === 'loading') return <p role='status'>Loading submissions…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!opts) return null;
  const items = result.data;

  return (
    <section>
      <h1>Form submissions</h1>
      {items.length === 0 ? (
        <p>No submissions yet.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>Received</th>
              <th>Form</th>
              <th>Locale</th>
              <th>State</th>
              <th>Payload</th>
              <th>Actions</th>
            </tr>
          </thead>
          <tbody>
            {items.map((submission) => (
              <tr key={submission.id}>
                <td>{submission.createdAt}</td>
                <td>{submission.formId}</td>
                <td>{submission.locale}</td>
                <td>{submission.state}</td>
                <td>
                  <code>{JSON.stringify(submission.payload)}</code>
                </td>
                <td>
                  <SubmissionActions
                    opts={opts}
                    onChanged={reload}
                    submissionId={submission.id}
                    state={submission.state}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
