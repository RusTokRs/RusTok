'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  findThreadPostIndex,
  forumReadingLine,
  forumThreadPostSelector,
  type ThreadJump,
  type ThreadPostTarget,
} from './thread-navigation';
import { revealForumPostStart } from './reply-anchor';

/** DOM positioning is scoped to this mounted thread, never the whole forum document. */
export function useThreadNavigation({
  scopeKey,
  replies,
  hasMore,
  loadReplies,
  layoutKey,
}: {
  scopeKey: string;
  replies: readonly { id: string }[];
  hasMore: boolean;
  loadReplies?: (target: ThreadPostTarget) => Promise<ThreadJump | null>;
  layoutKey?: string;
}) {
  const loadedReplies = replies.length;
  const postsRef = useRef<HTMLDivElement>(null);
  const openingRef = useRef<HTMLDivElement>(null);
  const repliesRef = useRef<HTMLDivElement>(null);
  const scopeRef = useRef(scopeKey);
  scopeRef.current = scopeKey;
  const requestRef = useRef(0);
  const busyRef = useRef(false);
  const appliedJumpRef = useRef<{ key: string; post: number } | null>(null);
  const [position, setPosition] = useState({ key: scopeKey, post: 1 });
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [incomplete, setIncomplete] = useState<{ key: string; target: ThreadPostTarget } | null>(null);
  const [missingKey, setMissingKey] = useState<string | null>(null);
  const [jump, setJump] = useState<{ key: string; post: number } | null>(null);

  useEffect(() => {
    busyRef.current = false;
    ++requestRef.current;
    setBusyKey(null);
    setIncomplete(null);
    setMissingKey(null);
    setJump(null);
    return () => {
      ++requestRef.current;
    };
  }, [scopeKey]);

  useEffect(() => {
    const roots = [postsRef.current, openingRef.current, repliesRef.current]
      .filter((root): root is HTMLDivElement => root !== null);
    if (!roots.length) return;
    // Each owner-rendered column is ordered internally. Builder layouts may put
    // opening and replies in different columns or reverse their visual order.
    const groups = roots.map((root) => root.querySelectorAll<HTMLElement>(
      forumThreadPostSelector(),
    )).filter((posts) => posts.length > 0);
    let frame: number | null = null;
    let disposed = false;
    const measure = () => {
      frame = null;
      const first = groups[0]?.[0];
      const margin = first
        ? Number.parseFloat(window.getComputedStyle?.(first)?.scrollMarginTop ?? '')
        : NaN;
      const line = forumReadingLine(window.innerHeight, margin);
      if (line === undefined) return;
      let active: { post: number; top: number } | undefined;
      for (const posts of groups) {
        const index = findThreadPostIndex(posts.length, (i) => posts[i].getBoundingClientRect().top, line);
        if (index < 0) continue;
        const node = posts[index];
        const top = node.getBoundingClientRect().top;
        const post = Number(node.dataset.threadPostNumber);
        if (!Number.isFinite(top) || !Number.isSafeInteger(post) || post < 1) continue;
        // Compare the candidates from the bounded number of owned roots.
        // Prefer the closest post already crossed; otherwise the nearest upcoming post.
        if (!active || (top <= line
          ? active.top > line || top > active.top
          : active.top > line && top < active.top)) active = { post, top };
      }
      if (active) {
        const post = active.post;
        setPosition((prior) =>
          prior.key === scopeKey && prior.post === post
            ? prior
            : { key: scopeKey, post },
        );
      }
    };
    const schedule = () => {
      if (!disposed && frame === null) frame = window.requestAnimationFrame(measure);
    };
    window.addEventListener('scroll', schedule, { passive: true });
    window.addEventListener('resize', schedule);
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule);
    for (const root of roots) {
      resize?.observe(root);
      // A mobile outline can move the whole reading column without resizing its posts.
      if (root.parentElement) resize?.observe(root.parentElement);
    }
    schedule();
    return () => {
      disposed = true;
      window.removeEventListener('scroll', schedule);
      window.removeEventListener('resize', schedule);
      resize?.disconnect();
      if (frame !== null) window.cancelAnimationFrame(frame);
    };
  }, [scopeKey, replies, layoutKey]);

  // Paging commits first; scrolling before this effect would address the old DOM.
  useEffect(() => {
    if (!jump || jump.key !== scopeKey || appliedJumpRef.current === jump)
      return;
    const root = jump.post === 1
      ? openingRef.current ?? postsRef.current
      : repliesRef.current ?? postsRef.current;
    const target = root?.querySelector<HTMLElement>(
      forumThreadPostSelector(jump.post),
    );
    if (target) {
      revealForumPostStart(target);
      appliedJumpRef.current = jump;
    }
  }, [jump, scopeKey, replies, layoutKey]);

  const jumpToPost = useCallback(
    async (target: ThreadPostTarget) => {
      if (busyRef.current) return;
      if (target !== 'last' && (!Number.isSafeInteger(target) || target < 1))
        return;
      const request = ++requestRef.current;
      const isCurrent = () =>
        request === requestRef.current && scopeRef.current === scopeKey;
      busyRef.current = true;
      setBusyKey(scopeKey);
      setIncomplete(null);
      setMissingKey(null);
      try {
        let result: ThreadJump | null;
        if (
          target === 1 ||
          (target !== 'last' && target <= loadedReplies + 1) ||
          !hasMore
        ) {
          result = {
            post:
              target === 'last'
                ? loadedReplies + 1
                : Math.min(target, loadedReplies + 1),
            complete: true,
          };
        } else {
          result = (await loadReplies?.(target)) ?? null;
        }
        if (!isCurrent() || !result) return;
        if (!result.complete) setIncomplete({ key: scopeKey, target });
        // Keep the user's reading position on a failed walk, even when some pages arrived.
        if (result.failed) return;
        if (typeof target === 'number' && target > result.post) {
          if (result.complete) setMissingKey(scopeKey);
          return;
        }
        setJump({ key: scopeKey, post: result.post });
      } finally {
        if (isCurrent()) {
          busyRef.current = false;
          setBusyKey(null);
        }
      }
    },
    [scopeKey, loadedReplies, hasMore, loadReplies],
  );

  return {
    postsRef,
    openingRef,
    repliesRef,
    currentPost:
      position.key === scopeKey
        ? Math.min(position.post, loadedReplies + 1)
        : 1,
    isNavigating: busyKey === scopeKey,
    navigationIncomplete: incomplete?.key === scopeKey && incomplete.target === 'last' && hasMore,
    pendingPost: incomplete?.key === scopeKey && typeof incomplete.target === 'number' ? incomplete.target : undefined,
    postUnavailable: missingKey === scopeKey,
    jumpToPost,
  };
}
