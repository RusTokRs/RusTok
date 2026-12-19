import { isForumUuid, newForumUuid } from './identity';

export const MAX_FORUM_TOPIC_MOVE_REASON_LENGTH = 500;

export interface ForumTopicMoveCommand {
  operationId: string;
  topicId: string;
  targetCategoryId: string;
  reason: string;
}

export interface ForumTopicMoveReceipt {
  operationId: string;
  eventId: string;
  topicId: string;
  sourceCategoryId: string;
  targetCategoryId: string;
  actorId: string;
  reason: string;
  publishedReplyCount: number;
  movedAt: string;
}

export function newForumTopicMoveOperationId(): string {
  return newForumUuid();
}

export function buildForumTopicMoveCommand(input: {
  operationId: string;
  topic: { id: string; categoryId: string };
  targetCategory: { id: string };
  reason: string;
}): ForumTopicMoveCommand {
  const operationId = input.operationId.trim();
  const topicId = input.topic.id.trim();
  const sourceCategoryId = input.topic.categoryId.trim();
  const targetCategoryId = input.targetCategory.id.trim();

  if (!isForumUuid(operationId)) {
    throw new Error('Topic move operation identity is invalid.');
  }
  if (!isForumUuid(topicId)) {
    throw new Error('Choose a valid topic.');
  }
  if (!isForumUuid(sourceCategoryId)) {
    throw new Error('The source category identity is invalid.');
  }
  if (!isForumUuid(targetCategoryId)) {
    throw new Error('Choose a valid target category.');
  }
  if (sourceCategoryId === targetCategoryId) {
    throw new Error('The topic already belongs to the selected category.');
  }

  const reason = input.reason.trim();
  if (!reason) {
    throw new Error('Move reason is required.');
  }
  if ([...reason].length > MAX_FORUM_TOPIC_MOVE_REASON_LENGTH) {
    throw new Error(
      'Move reason must not exceed ' +
        MAX_FORUM_TOPIC_MOVE_REASON_LENGTH +
        ' characters.'
    );
  }
  if (/[\u0000-\u001f\u007f]/u.test(reason)) {
    throw new Error('Move reason must not contain control characters.');
  }

  return { operationId, topicId, targetCategoryId, reason };
}
