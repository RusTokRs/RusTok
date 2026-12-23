'use client';

import React, { useState } from 'react';
import { ChevronUp, ChevronDown } from 'lucide-react';
import { useTranslations } from '@rustok/next-fluent';
import { parseThreadPostNumber, type ThreadPostTarget } from './thread-navigation';

interface TimelineScrollerProps {
  currentPost: number;
  totalPosts: number;
  onJumpToPost?: (postNumber: ThreadPostTarget) => void;
  isNavigating?: boolean;
  compact?: boolean;
  pendingPost?: number;
  postUnavailable?: boolean;
}

export function TimelineScroller({
  currentPost,
  totalPosts,
  onJumpToPost,
  isNavigating = false,
  compact = false,
  pendingPost,
  postUnavailable = false,
}: TimelineScrollerProps) {
  const forum = useTranslations('Forum');
  const [input, setInput] = useState('');
  const target = parseThreadPostNumber(input);
  const disabled = isNavigating || !onJumpToPost;
  if (totalPosts <= 1 && !postUnavailable && pendingPost === undefined) return null;

  const percentage = Math.min(
    100,
    Math.max(0, Math.round((currentPost / totalPosts) * 100))
  );

  return (
    <aside aria-busy={isNavigating} className={`flex min-w-0 items-center gap-2 rounded-2xl border border-border bg-card/80 p-2 shadow-sm backdrop-blur ${compact ? "flex-wrap justify-between" : "sticky top-20 flex-col"}`}>
      <button
        type="button"
        disabled={isNavigating || !onJumpToPost}
        onClick={() => onJumpToPost?.(1)}
        className="rounded-xl p-1.5 text-muted-foreground transition hover:bg-muted hover:text-foreground disabled:opacity-50"
        title={forum('jumpToBeginning')}
        aria-label={forum('jumpToBeginning')}
      >
        <ChevronUp className="h-4 w-4" />
      </button>

      <div className={`flex shrink-0 items-center py-1 ${compact ? "gap-2" : "flex-col"}`}>
        <span className="text-xs font-bold text-foreground">{currentPost}</span>
        <div role="progressbar" aria-label={forum('postNumber')} aria-valuemin={1} aria-valuemax={totalPosts} aria-valuenow={currentPost} className={`my-1.5 h-16 w-1 overflow-hidden rounded-full bg-muted ${compact ? "sr-only" : ""}`}>
          <svg
            aria-hidden="true"
            className="block h-full w-full"
            preserveAspectRatio="none"
            viewBox="0 0 4 100"
          >
            <rect
              className="fill-primary transition-all duration-300"
              x="0"
              y="0"
              width="4"
              height={`${percentage}`}
            />
          </svg>
        </div>
        {compact && <span aria-hidden="true" className="text-xs text-muted-foreground">/</span>}
        <span className="text-[10px] text-muted-foreground">{totalPosts}</span>
      </div>

      <button
        type="button"
        disabled={isNavigating || !onJumpToPost}
        onClick={() => onJumpToPost?.('last')}
        className="rounded-xl p-1.5 text-muted-foreground transition hover:bg-muted hover:text-foreground disabled:opacity-50"
        title={forum('jumpToEnd')}
        aria-label={forum('jumpToEnd')}
      >
        <ChevronDown className="h-4 w-4" />
      </button>
      <form className={compact ? "grid w-full min-w-0 basis-full grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-1" : "flex w-full min-w-0 max-w-36 flex-col gap-1"} onSubmit={(event) => {
        event.preventDefault();
        if (!disabled && target !== undefined) onJumpToPost?.(target);
      }}>
        <input type="text" inputMode="numeric" required
          aria-label={forum('postNumber')} placeholder={forum('postNumber')}
          aria-invalid={input.length > 0 && target === undefined}
          value={input} onChange={(event) => setInput(event.currentTarget.value)}
          disabled={disabled}
          className="w-full min-w-0 rounded-lg border border-border bg-background px-2 py-1 text-xs disabled:opacity-60" />
        <button type="submit" disabled={disabled || target === undefined}
          className="min-w-0 rounded-lg border border-border px-2 py-1 text-xs [overflow-wrap:anywhere] hover:bg-muted disabled:opacity-60">
          {forum('jumpToPost')}
        </button>
        {pendingPost !== undefined && (
          <button type="button" disabled={disabled} onClick={() => onJumpToPost?.(pendingPost)}
            className="col-span-2 min-w-0 rounded-lg px-2 text-xs text-primary [overflow-wrap:anywhere] hover:underline disabled:opacity-60">
            {forum('continueToPost')}
          </button>
        )}
        {postUnavailable && <p role="status" className="col-span-2 min-w-0 text-center text-xs text-muted-foreground [overflow-wrap:anywhere]">{forum('postUnavailable')}</p>}
      </form>
    </aside>
  );
}

/** The reading pane exposes the same bounded end jump where the loaded replies stop. */
export function ThreadEndContinuation({ busy, onResume }: {
  busy: boolean;
  onResume: () => void;
}) {
  const forum = useTranslations('Forum');
  return (
    <div className="space-y-2">
      <p role="status" className="text-xs text-muted-foreground">{forum('morePostsToEnd')}</p>
      <button type="button" onClick={onResume} disabled={busy}
        className="rounded-xl border border-border px-3 py-1.5 text-xs font-semibold text-primary hover:bg-muted disabled:opacity-50">
        {forum('jumpToEnd')}
      </button>
    </div>
  );
}
