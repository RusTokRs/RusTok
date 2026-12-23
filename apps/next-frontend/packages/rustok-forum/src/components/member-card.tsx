'use client';

import React, { createContext, useContext, useMemo, useState } from 'react';
import type { ForumMemberCard } from '../api/forum';

export const MemberCardContext = createContext<Map<string, ForumMemberCard>>(new Map());

export function MemberCardProvider({
  cards,
  children,
}: {
  cards: ForumMemberCard[];
  children: React.ReactNode;
}) {
  const cardMap = useMemo(() => {
    const map = new Map<string, ForumMemberCard>();
    for (const card of cards) {
      map.set(card.userId, card);
    }
    return map;
  }, [cards]);

  return (
    <MemberCardContext.Provider value={cardMap}>
      {children}
    </MemberCardContext.Provider>
  );
}

function ForumAuthorAvatar({ url, initials, label, decorative = false }: { url?: string | null; initials: string; label: string; decorative?: boolean }) {
  const [failed, setFailed] = useState(false);
  return (
    <div role="img" aria-label={label} aria-hidden={decorative || undefined} className="relative flex h-7 w-7 shrink-0 items-center justify-center overflow-hidden rounded-full bg-primary/10 text-xs font-bold text-primary">
      <span aria-hidden="true">{initials}</span>
      {url && !failed && (
        <img src={url} alt="" loading="lazy" decoding="async"
          className="absolute inset-0 h-full w-full object-cover" onError={() => setFailed(true)} />
      )}
    </div>
  );
}

export function AuthorBadge({ authorId, compact = false }: { authorId: string | null; compact?: boolean }) {
  const cardMap = useContext(MemberCardContext);
  if (!authorId) return null;

  const card = cardMap.get(authorId);
  if (!card) return null;

  const displayName = card.profile.displayName?.trim() ? card.profile.displayName : card.profile.handle;
  const initials = displayName.trim().split(/\s+/u).filter(Boolean)
    .slice(0, 2).map((part) => Array.from(part)[0]).join('').toUpperCase() || '?';
  const profileLocale = card.profile.preferredLocale || 'und';

  if (compact) {
    return (
      <div className="forum-member-card inline-flex min-w-0 max-w-full items-center gap-2">
        <ForumAuthorAvatar key={card.avatarUrl ?? ''} url={card.avatarUrl} label={displayName} initials={initials} decorative />
        <bdi lang={profileLocale} dir="auto" title={`@${card.profile.handle}`}
          className="min-w-0 truncate text-xs font-medium text-foreground">{displayName}</bdi>
      </div>
    );
  }

  return (
    <div className="forum-member-card inline-flex max-w-full items-center gap-2 rounded-xl border border-border bg-background/70 px-2.5 py-1.5 shadow-xs">
      <ForumAuthorAvatar key={card.avatarUrl ?? ''} url={card.avatarUrl} label={displayName} initials={initials} />
      <div className="min-w-0">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-1.5 gap-y-0.5">
          <span lang={profileLocale} dir="auto" className="truncate text-xs font-semibold text-foreground">
            {displayName}
          </span>
          <span className="truncate text-[11px] text-muted-foreground" dir="ltr">
            @{card.profile.handle}
          </span>
        </div>
        <div className="flex flex-wrap gap-x-2 text-[10px] text-muted-foreground">
          <span>{card.forumStats.topicCount} topics</span>
          <span>•</span>
          <span>{card.forumStats.replyCount} replies</span>
          {card.forumStats.solutionCount > 0 && (
            <>
              <span>•</span>
              <span className="text-emerald-600 dark:text-emerald-400">
                {card.forumStats.solutionCount} solutions
              </span>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
