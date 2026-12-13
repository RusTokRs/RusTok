'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { buttonVariants } from '@/shared/ui/shadcn/button';
import { cn } from '@/shared/lib/utils';
import { PageContainer } from '@/widgets/app-shell';
import { ForumReplyEditor } from '../components/forum-reply-editor';
import { getForumTopic, listForumTopics } from '../api/forum';

export function ForumReplyComposer({
  requestedTopicId,
  preservedQueryEntries
}: {
  requestedTopicId?: string | null;
  preservedQueryEntries: [string, string][];
}) {
  const { scope, graphqlScope: gqlOpts, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!gqlOpts) throw new Error('Sign in to compose forum posts.');
    const topics = await listForumTopics(gqlOpts);
    const selectedTopicSummary = requestedTopicId
      ? (topics.find((topic) => topic.id === requestedTopicId) ?? null)
      : null;
    const selectedTopic = selectedTopicSummary
      ? await getForumTopic(
          selectedTopicSummary.id,
          gqlOpts,
          selectedTopicSummary.locale
        )
      : null;
    return { topics, selectedTopicSummary, selectedTopic };
  }, [gqlOpts, requestedTopicId]);
  const { result } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading forum…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!gqlOpts) return null;
  const { topics, selectedTopicSummary, selectedTopic } = result.data;
  return (
    <PageContainer
      scrollable
      pageTitle='Forum Reply Composer'
      pageDescription={
        selectedTopic
          ? 'Draft richtext replies for the selected forum topic.'
          : 'Draft richtext replies for forum topics.'
      }
      pageHeaderAction={
        <form method='get' className='flex items-center gap-2'>
          {preservedQueryEntries.map(([key, value]) => (
            <input
              key={`${key}:${value}`}
              type='hidden'
              name={key}
              value={value}
            />
          ))}
          <select
            name='topic_id'
            defaultValue={selectedTopicSummary?.id ?? ''}
            className='border-input bg-background h-9 min-w-60 rounded-md border px-3 text-sm'
          >
            {!selectedTopicSummary && <option value=''>Select a topic</option>}
            {topics.map((topic) => (
              <option
                key={topic.id}
                value={topic.id}
                lang={topic.effectiveLocale}
                dir='auto'
              >
                {topic.title}
              </option>
            ))}
          </select>
          <button
            className={cn(buttonVariants({ variant: 'outline' }), 'h-9')}
            type='submit'
          >
            Open
          </button>
        </form>
      }
    >
      {selectedTopic ? (
        <ForumReplyEditor
          key={JSON.stringify([scope?.key, selectedTopic.id])}
          topicId={selectedTopic.id}
          initialContentLocale={selectedTopic.effectiveLocale}
          gqlOpts={gqlOpts}
        />
      ) : (
        <div className='text-muted-foreground rounded-md border border-dashed p-6 text-sm'>
          {requestedTopicId
            ? 'The selected forum topic is unavailable.'
            : 'Select a topic to compose a reply.'}
        </div>
      )}
    </PageContainer>
  );
}
