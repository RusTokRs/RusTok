'use client';

import { Reply } from 'lucide-react';
import { useTranslations } from '@rustok/next-fluent';
import { forumThreadParentLink } from './thread-outline';

export function ThreadParentLink({ parentId, postNumbers }: {
  parentId?: string | null;
  postNumbers: ReadonlyMap<string, number>;
}) {
  const forum = useTranslations('Forum');
  const link = forumThreadParentLink(parentId, postNumbers);
  if (!link) return null;
  return (
    <a href={link.href}
      className="mt-3 inline-flex items-center gap-1 text-xs text-muted-foreground hover:underline">
      <Reply className="h-3 w-3" aria-hidden="true" />
      {forum('inReplyToPost', { number: link.number })}
    </a>
  );
}
