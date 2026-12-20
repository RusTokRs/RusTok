export type TopicFilterTab = 'latest' | 'top' | 'unread' | 'solved';

/** These narrow the selection. Top changes order, not membership. */
export function hasTopicFeedNarrowing(tab: TopicFilterTab, query: string, tagId?: string): boolean {
  return Boolean(tagId || query.trim() || tab === 'solved' || tab === 'unread');
}

/** Wire values of the canonical Forum owner selection, never a local topic predicate. */
export function topicFeedSelection(tab: TopicFilterTab, query: string) {
  return {
    search: query.trim() || undefined,
    order: tab === 'top' ? ('TOP' as const) : ('LATEST' as const),
    solvedOnly: tab === 'solved',
  };
}
