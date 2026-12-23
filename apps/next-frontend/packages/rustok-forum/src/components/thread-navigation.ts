/** Interactive navigation is bounded per click, unlike a background scan of a whole thread. */
export const MAX_THREAD_NAVIGATION_PAGES = 20;
export type ThreadPostTarget = number | 'last';
export type ThreadJump = { post: number; complete: boolean; failed?: true };
export type ThreadReplyPage<T> = { items: T[]; nextCursor: string | null };

const MAX_THREAD_POST_NUMBER = 0xffffffff;

/** Post identifiers accept decimal digits from common localized numeric keyboards.
 * The u32 owner bound is unchanged; no grouping, signs, fractions or bidi controls. */
export function parseThreadPostNumber(value: string): number | undefined {
  let number = 0;
  for (const character of value.trim()) {
    const code = character.charCodeAt(0);
    const base = [0x30, 0x660, 0x6f0, 0xff10].find(
      (start) => code >= start && code <= start + 9
    );
    if (base === undefined) return undefined;
    number = number * 10 + (code - base);
    if (number > MAX_THREAD_POST_NUMBER) return undefined;
  }
  return number > 0 ? number : undefined;
}

/** Keep the loaded prefix in owner order; the opaque cursor, not replyCount, proves the end. */
export async function loadThreadReplyPages<T extends { id: string }>({
  items,
  nextCursor,
  target,
  replyId,
  onError,
  loadPage,
  isCurrent,
}: ThreadReplyPage<T> & {
  target?: ThreadPostTarget;
  replyId?: string;
  /** An interactive jump can preserve its last confirmed cursor for a retry. */
  onError?: (error: unknown) => void;
  loadPage: (after: string) => Promise<ThreadReplyPage<T>>;
  isCurrent: () => boolean;
}): Promise<ThreadReplyPage<T> | null> {
  if (
    target !== undefined &&
    target !== 'last' &&
    (!Number.isSafeInteger(target) || target < 1)
  ) {
    throw new Error('Invalid thread post number');
  }
  const merged = new Map(items.map((item) => [item.id, item]));
  const seen = new Set<string>();
  let cursor = nextCursor;
  const budget = target === undefined && replyId === undefined ? 1 : MAX_THREAD_NAVIGATION_PAGES;
  for (let pages = 0; cursor && pages < budget; pages++) {
    if (!isCurrent()) return null;
    if (replyId !== undefined ? merged.has(replyId)
        : target !== undefined && target !== 'last' && merged.size + 1 >= target) break;
    seen.add(cursor);
    try {
      const page = await loadPage(cursor);
      if (!isCurrent()) return null;
      if (page.nextCursor !== null && seen.has(page.nextCursor)) {
        throw new Error('Forum reply cursor did not advance');
      }
      for (const item of page.items) merged.set(item.id, item);
      cursor = page.nextCursor;
    } catch (error) {
      if (!isCurrent()) return null;
      if (!onError) throw error;
      onError(error);
      break;
    }
  }
  return isCurrent()
    ? { items: Array.from(merged.values()), nextCursor: cursor }
    : null;
}

export function threadJumpResult<T>(
  page: ThreadReplyPage<T>,
  target: ThreadPostTarget,
  failed = false,
): ThreadJump {
  const lastLoadedPost = page.items.length + 1;
  return {
    post: target === 'last' ? lastLoadedPost : Math.min(target, lastLoadedPost),
    complete:
      page.nextCursor === null ||
      (target !== 'last' && target <= lastLoadedPost),
    ...(failed ? { failed: true as const } : {}),
  };
}

/** Cursor exhaustion is the exact visible total; before then, owner counts are only an estimate. */
export function threadPostTotal(
  replies: number,
  ownerTotal: number,
  hasMore: boolean,
): number {
  return hasMore ? Math.max(replies + 2, ownerTotal + 1) : replies + 1;
}

/** The anchor's actual CSS scroll margin determines the reading line; one pixel
 * of tolerance keeps an aligned post active even with fractional layout. */
export function forumReadingLine(viewportHeight: number, scrollMarginTop: number): number | undefined {
  if (!Number.isFinite(viewportHeight) || viewportHeight <= 0) return undefined;
  const line = Number.isFinite(scrollMarginTop) && scrollMarginTop >= 0
    ? scrollMarginTop + 1
    : viewportHeight * 0.25;
  return Math.min(line, Math.max(0, viewportHeight - 1));
}

/** Find the post crossing the reading line in O(log n), including tall posts. */
export function findThreadPostIndex(
  count: number,
  topAt: (index: number) => number,
  line: number,
): number {
  if (count === 0) return -1;
  let low = 0;
  let high = count;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (topAt(middle) <= line) low = middle + 1;
    else high = middle;
  }
  return Math.max(0, low - 1);
}

/** These direct paths address only forum-owned post roots, not rich-text descendants. */
export const FORUM_REPLY_POST_SELECTOR =
  ':scope > [data-forum-thread-replies] > [data-forum-reply-list] > article[data-thread-post-number]';
const FORUM_OPENING_POST_SELECTOR = ':scope > [data-thread-post-number="1"]';

export function forumThreadPostSelector(post?: number): string {
  if (post === undefined) return `${FORUM_OPENING_POST_SELECTOR}, ${FORUM_REPLY_POST_SELECTOR}`;
  if (post === 1) return FORUM_OPENING_POST_SELECTOR;
  return `${FORUM_REPLY_POST_SELECTOR}[data-thread-post-number="${post}"]`;
}
