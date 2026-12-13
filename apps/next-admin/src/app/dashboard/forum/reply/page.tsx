import type { SearchParams } from 'nuqs/server';
import {
  listRouteQueryEntries,
  readRouteSelection
} from '@/shared/lib/route-selection';
import { ForumReplyComposer } from '@rustok/forum-admin';

export const metadata = {
  title: 'Dashboard: Forum Reply Composer'
};

type PageProps = {
  searchParams: Promise<SearchParams>;
};

export default async function Page({ searchParams }: PageProps) {
  const params = await searchParams;
  return (
    <ForumReplyComposer
      requestedTopicId={readRouteSelection(params, 'topic_id')}
      preservedQueryEntries={listRouteQueryEntries(params, ['topic_id'])}
    />
  );
}
