import type { ForumTopicDetail } from '../api/forum';
import { forumTagHref } from './category-route';

export function TopicTags({ terms, indexHref, locale }: {
  terms: ForumTopicDetail['tagTerms'];
  indexHref: string;
  locale: string;
}) {
  if (terms.length === 0) return null;
  return (
    <div className="flex flex-wrap gap-1.5" lang={locale}>
      {terms.map(({ id, name }) => (
        <a key={id} href={forumTagHref(indexHref, id)} dir="auto"
          className="rounded-full border border-border px-2.5 py-0.5 text-xs text-muted-foreground hover:underline">
          #{name}
        </a>
      ))}
    </div>
  );
}
