import { graphqlRequest } from '@/shared/api/graphql';
import type { OAuthAppSession } from './api';

const ACCESS_FIELDS =
  'generation signer { kid algorithm verificationOnly { kid algorithm } }';
const STATUS = `query AccessSigningStatus { accessJwtSigningStatus { ${ACCESS_FIELDS} } }`;
const REVIEW = `
  query AccessSigningReview($generation: String!, $kid: String!) {
    accessJwtSigningStatus { ${ACCESS_FIELDS} }
    isolatedAccessJwtPromotionReady(expectedGeneration: $generation, kid: $kid)
    devAccessJwtActivationAvailable(expectedGeneration: $generation, kid: $kid)
  }
`;

type Key = { kid: string; algorithm: string };
export type AccessSigningSelection = { generation: string; kid: string };
export type AccessSigningReview = {
  accessJwtSigningStatus: {
    generation: string;
    signer: (Key & { verificationOnly: Key[] }) | null;
  } | null;
  isolatedAccessJwtPromotionReady?: boolean;
  devAccessJwtActivationAvailable?: boolean;
};

export function accessSigningReview(
  session: OAuthAppSession,
  selection?: AccessSigningSelection
) {
  return graphqlRequest<
    AccessSigningSelection | undefined,
    AccessSigningReview
  >(selection ? REVIEW : STATUS, selection, undefined, session.tenantSlug, {
    tenantId: session.tenantId,
    expectedSessionId: session.expectedSessionId
  });
}

export function reviewedArguments(
  review: AccessSigningReview,
  selection: AccessSigningSelection
) {
  const status = review.accessJwtSigningStatus;
  if (
    review.isolatedAccessJwtPromotionReady !== true ||
    status?.generation !== selection.generation ||
    !status.signer?.verificationOnly.some((key) => key.kid === selection.kid) ||
    selection.generation.trim() !== selection.generation ||
    !/^[1-9][0-9]{0,18}$/.test(selection.generation) ||
    BigInt(selection.generation) >= BigInt('9223372036854775807') ||
    selection.kid.length === 0 ||
    selection.kid.length > 64 ||
    /[^A-Za-z0-9_-]/.test(selection.kid)
  ) {
    return null;
  }
  return `--expected-generation=${selection.generation} --kid=${selection.kid}`;
}

const ACTIVATE = `
  mutation ActivateDevAccessJwt($generation: String!, $kid: String!) {
    activateDevAccessJwt(expectedGeneration: $generation, kid: $kid)
  }
`;

export async function activateAccessSigning(
  session: OAuthAppSession,
  selection: AccessSigningSelection
) {
  const response = await graphqlRequest<
    AccessSigningSelection,
    { activateDevAccessJwt: string }
  >(ACTIVATE, selection, undefined, session.tenantSlug, {
    tenantId: session.tenantId,
    expectedSessionId: session.expectedSessionId
  });
  return response.activateDevAccessJwt;
}
