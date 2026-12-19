'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import {
  listForumCategories,
  listForumTopics,
  type ForumCategoryOption,
  type ForumTopicSummary
} from '../api/forum';
import { ForumTopicFork } from '../components/forum-topic-fork';
import { ForumTopicMerge } from '../components/forum-topic-merge';
import { ForumTopicSlugRename } from '../components/forum-topic-slug-rename';
import { ForumTopicReplyRange } from '../components/forum-topic-reply-range';
import { ForumTopicSplit } from '../components/forum-topic-split';
import { ForumTopicMove } from '../components/forum-topic-move';

const operations = {
  fork: ForumTopicFork,
  merge: ForumTopicMerge,
  'rename-slug': ForumTopicSlugRename,
  'reply-range': ForumTopicReplyRange,
  split: ForumTopicSplit
};

export function ForumTopicOperation({
  operation
}: {
  operation: keyof typeof operations | 'move';
}) {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  const load = useCallback(async (): Promise<{
    topics: ForumTopicSummary[];
    categories?: ForumCategoryOption[];
  }> => {
    if (!graphqlScope) throw new Error('Sign in to manage forum topics.');
    const topics = await listForumTopics(graphqlScope);
    if (operation !== 'move') return { topics };
    const categories = await listForumCategories(graphqlScope);
    return { topics, categories };
  }, [graphqlScope, operation]);
  const { result, reload } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading topics…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;

  if (operation === 'move') {
    return (
      <ForumTopicMove
        key={scope?.key}
        topics={result.data.topics}
        categories={result.data.categories ?? []}
        gqlOpts={graphqlScope}
        onChanged={reload}
      />
    );
  }

  const Workspace = operations[operation];
  return (
    <Workspace
      key={scope?.key}
      topics={result.data.topics}
      gqlOpts={graphqlScope}
      onChanged={reload}
    />
  );
}
