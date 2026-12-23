'use client';

/**
 * Reply deep links are authored by the forum module: the notification fan-out emits
 * `/modules/forum?category=…&topic=…&reply=<uuid>` and the search projection appends
 * `?reply=<uuid>` to the canonical topic route. The value therefore arrives from a URL and is
 * untrusted input, so it is validated as a UUID before it is interpolated into a DOM selector, and
 * it is resolved against the post each thread renderer tags with
 * `data-forum-post data-target-kind="REPLY" data-target-id`.
 */
const FORUM_REPLY_ID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NIL_UUID = '00000000-0000-0000-0000-000000000000';
const FOCUS_HIGHLIGHT_MS = 2600;

export function isForumReplyId(value: string | null | undefined): value is string {
  return typeof value === 'string' && value.length === 36 && value !== NIL_UUID && FORUM_REPLY_ID_PATTERN.test(value);
}

/** Align the beginning of a post below its scroll margin, including tall posts. */
export function revealForumPostStart(
  target: HTMLElement,
  reducedMotion = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true,
) {
  target.focus({ preventScroll: true });
  target.scrollIntoView({ behavior: reducedMotion ? 'instant' : 'smooth', block: 'start' });
}

/**
 * Focuses and highlights a rendered reply in this thread only.
 */
export function focusForumReplyPost(replyId: string, root: HTMLElement | null): boolean {
  if (!isForumReplyId(replyId)) {
    return false;
  }
  const target = root?.querySelector<HTMLElement>(
    `:scope > [data-forum-thread-replies] > [data-forum-reply-list] > article[data-thread-post-number][data-forum-post][data-target-kind="REPLY"][data-target-id="${replyId}"]`
  );
  if (!target) {
    return false;
  }
  revealForumPostStart(target);
  target.dataset.focused = 'true';
  window.setTimeout(() => {
    delete target.dataset.focused;
  }, FOCUS_HIGHLIGHT_MS);
  return true;
}
