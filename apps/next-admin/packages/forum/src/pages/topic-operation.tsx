'use client';

import { useCallback } from 'react';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { listForumTopics } from '../api/forum';
import { ForumTopicFork } from '../components/forum-topic-fork';
import { ForumTopicMerge } from '../components/forum-topic-merge';
import { ForumTopicSlugRename } from '../components/forum-topic-slug-rename';
import { ForumTopicReplyRange } from '../components/forum-topic-reply-range';
import { ForumTopicSplit } from '../components/forum-topic-split';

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
  operation: keyof typeof operations;
}) {
  const { graphqlScope, scope, loading } = useDashboardSessionScope();
  const load = useCallback(async () => {
    if (!graphqlScope) throw new Error('Sign in to manage forum topics.');
    return listForumTopics(graphqlScope);
  }, [graphqlScope]);
  const { result, reload } = useAdminQuery(load);
  if (loading || result.status === 'loading')
    return <p role='status'>Loading topics…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!graphqlScope) return null;
  const Workspace = operations[operation];
  return (
    <Workspace
      key={scope?.key}
      topics={result.data}
      gqlOpts={graphqlScope}
      onChanged={reload}
    />
  );
}
