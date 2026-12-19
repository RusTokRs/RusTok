'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { cn } from '@/shared/lib/utils';
import { buttonVariants } from '@/shared/ui/shadcn/button';
import { PageContainer } from '@/widgets/app-shell';
import Link from 'next/link';
import { ForumTopicEditor } from '../components/forum-topic-editor';
import {
  getForumTopic,
  listForumTopics,
  listForumCategories
} from '../api/forum';

export function ForumTopicComposer({
  requestedTopicId,
  preservedQueryEntries
}: {
  requestedTopicId?: string | null;
  preservedQueryEntries: [string, string][];
}) {
  const { scope, graphqlScope: gqlOpts, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!gqlOpts) throw new Error('Sign in to compose forum posts.');
    const [topics, categories] = await Promise.all([
      listForumTopics(gqlOpts),
      listForumCategories(gqlOpts)
    ]);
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
    return { topics, selectedTopicSummary, selectedTopic, categories };
  }, [gqlOpts, requestedTopicId]);
  const { result, reload } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading forum…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!gqlOpts) return null;
  const { topics, selectedTopicSummary, selectedTopic, categories } =
    result.data;
  return (
    <PageContainer
      scrollable
      pageTitle='Forum Topic Composer'
      pageDescription={
        selectedTopic
          ? 'Edit the selected forum topic translation.'
          : 'Create a forum topic with the shared richtext editor.'
      }
      pageHeaderAction={
        <div className='flex items-center gap-2'>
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
              <option value=''>New topic</option>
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
          {selectedTopic && (
            <Link
              href='/dashboard/forum/topic'
              className={cn(buttonVariants(), 'h-9')}
            >
              New topic
            </Link>
          )}
        </div>
      }
    >
      {!requestedTopicId || selectedTopic ? (
        <ForumTopicEditor
          key={JSON.stringify([scope?.key, selectedTopic?.id])}
          initialData={selectedTopic}
          categories={categories}
          gqlOpts={gqlOpts}
          onChanged={reload}
        />
      ) : (
        <div className='text-muted-foreground rounded-md border border-dashed p-6 text-sm'>
          The selected forum topic is unavailable.
        </div>
      )}
    </PageContainer>
  );
}
