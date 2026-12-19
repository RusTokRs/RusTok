import type { SearchParams } from 'nuqs/server';
import {
  listRouteQueryEntries,
  readRouteSelection
} from '@/shared/lib/route-selection';
import { ForumTopicComposer } from '@rustok/forum-admin';

export const metadata = {
  title: 'Dashboard: Forum Topic Composer'
};

type PageProps = {
  searchParams: Promise<SearchParams>;
};

export default async function Page({ searchParams }: PageProps) {
  const params = await searchParams;
  return (
    <ForumTopicComposer
      requestedTopicId={readRouteSelection(params, 'topic_id')}
      preservedQueryEntries={listRouteQueryEntries(params, ['topic_id'])}
    />
  );
}
