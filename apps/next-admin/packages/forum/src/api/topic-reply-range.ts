import { graphqlRequest } from '@/lib/graphql';
import type { GqlOpts } from './forum';
import type {
  ForumReplyRangeMoveCommand,
  ForumReplyRangeMoveReceipt
} from '../core/topic-reply-range';

export async function moveForumTopicReplyRange(
  command: ForumReplyRangeMoveCommand,
  opts: Pick<GqlOpts, 'expectedSessionId'> = {}
): Promise<ForumReplyRangeMoveReceipt> {
  const mutation = `
    mutation MoveForumTopicReplyRange(
      $sourceTopicId: UUID!
      $input: MoveForumTopicReplyRangeGraphqlInput!
    ) {
      moveForumTopicReplyRange(
        sourceTopicId: $sourceTopicId
        input: $input
      ) {
        operationId
        eventId
        sourceTopicId
        targetTopicId
        sourceCategoryId
        targetCategoryId
        actorId
        reason
        sourceStartPosition
        sourceEndPosition
        targetStartPosition
        targetEndPosition
        movedReplyCount
        movedPublishedReplyCount
        sourceResultingPublishedReplyCount
        targetResultingPublishedReplyCount
        movedSolutionReplyId
        sourceResultingSolutionReplyId
        targetResultingSolutionReplyId
        movedAt
      }
    }
  `;

  const data = await graphqlRequest<
    {
      sourceTopicId: string;
      input: {
        operationId: string;
        targetTopicId: string;
        startPosition: number;
        endPosition: number;
        reason: string;
      };
    },
    { moveForumTopicReplyRange: ForumReplyRangeMoveReceipt }
  >(
    mutation,
    {
      sourceTopicId: command.sourceTopicId,
      input: {
        operationId: command.operationId,
        targetTopicId: command.targetTopicId,
        startPosition: command.startPosition,
        endPosition: command.endPosition,
        reason: command.reason
      }
    },
    undefined,
    undefined,
    { expectedSessionId: opts.expectedSessionId }
  );

  return data.moveForumTopicReplyRange;
}
