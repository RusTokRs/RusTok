import type { ForumReplyDetail } from '../api/forum';

export const THREAD_START = 'forum-thread-top';
export const THREAD_REPLIES = 'forum-thread-replies';

export function threadReplyAnchor(id: string): string {
  return `forum-reply-${id}`;
}

/** Outline and parent links refer only to posts the owner has returned. */
export function forumThreadOutline(
  replies: readonly Pick<ForumReplyDetail, 'id'>[],
  topicTitle: string,
  repliesTitle: string,
) {
  const postNumbers = new Map(replies.map((reply, index) => [reply.id, index + 2]));
  const items = [{ id: THREAD_START, text: topicTitle, level: 2 }];
  if (replies.length > 0) {
    items.push({ id: THREAD_REPLIES, text: repliesTitle, level: 2 });
    for (const [id, number] of postNumbers) {
      items.push({ id: threadReplyAnchor(id), text: `#${number}`, level: 3 });
    }
  }
  return { items, postNumbers };
}
