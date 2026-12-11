import { AdminGraphqlGatewayError, GraphqlError } from '@/lib/graphql';

const RBAC_REFUSAL_CODES = new Set([
  'BAD_USER_INPUT',
  'CONFLICT',
  'NOT_FOUND',
  'PERMISSION_DENIED'
]);

/** Only known owner refusals are suitable for displaying in a role dialog. */
export function roleMutationFailureDetail(error: unknown): string | null {
  if (
    !(error instanceof GraphqlError) ||
    error instanceof AdminGraphqlGatewayError ||
    (error.outcome !== undefined && error.outcome !== 'rejected') ||
    !error.code ||
    !RBAC_REFUSAL_CODES.has(error.code)
  ) {
    return null;
  }
  return error.message.trim() || null;
}
