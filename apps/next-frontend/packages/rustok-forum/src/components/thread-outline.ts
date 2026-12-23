import type { ForumReplyDetail } from '../api/forum';

export const THREAD_START = 'forum-thread-top';
export const THREAD_REPLIES = 'forum-thread-replies';

export function threadReplyAnchor(id: string): string {
  return `forum-reply-${id}`;
}

/** Highlight only the opening post or a reply actually in the loaded thread. */
export function forumThreadActiveAnchor(
  replies: readonly Pick<ForumReplyDetail, 'id'>[],
  postNumber: number,
): string {
  if (!Number.isSafeInteger(postNumber) || postNumber <= 1) return THREAD_START;
  const reply = replies[postNumber - 2];
  return reply ? threadReplyAnchor(reply.id) : THREAD_START;
}

/** Outline and parent links refer only to posts the owner has returned. */
export function forumThreadPostNumbers(replies: readonly Pick<ForumReplyDetail, 'id'>[]) {
  return new Map(replies.map((reply, index) => [reply.id, index + 2]));
}

export function forumThreadParentLink(parentId: string | null | undefined, postNumbers: ReadonlyMap<string, number>) {
  if (!parentId) return undefined;
  const number = postNumbers.get(parentId);
  return number === undefined ? undefined : { href: `#${threadReplyAnchor(parentId)}`, number };
}

export function forumThreadOutline(
  replies: readonly Pick<ForumReplyDetail, 'id' | 'isSolution'>[],
  topicTitle: string,
  repliesTitle: string,
  acceptedAnswerTitle: string,
) {
  const postNumbers = forumThreadPostNumbers(replies);
  const items = [{ id: THREAD_START, text: topicTitle, level: 2 }];
  if (replies.length > 0) {
    items.push({ id: THREAD_REPLIES, text: repliesTitle, level: 2 });
    const acceptedId = replies.find(reply => reply.isSolution)?.id;
    for (const [id, number] of postNumbers) {
      const text = id === acceptedId ? `#${number} · ${acceptedAnswerTitle}` : `#${number}`;
      items.push({ id: threadReplyAnchor(id), text, level: 3 });
    }
  }
  return { items, postNumbers };
}
