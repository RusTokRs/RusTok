/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { storefrontGraphql } from '@/shared/lib/graphql';
import type {
  ProfilesStorefrontFollowState,
  ProfilesStorefrontPage,
  ProfilesStorefrontProfile,
  SetProfilesStorefrontFollowCommand
} from './types';

type GraphqlExecutor = typeof storefrontGraphql;

export const PROFILE_QUERY = `
  query ProfilesStorefrontProfile($handle: String!, $locale: String) {
    profile: profileByHandle(handle: $handle, locale: $locale) {
      userId
      handle
      displayName
      bio
      tags
      avatarMediaId
      bannerMediaId
      avatarImage { url alt width height mimeType }
      bannerImage { url alt width height mimeType }
      preferredLocale
      visibility
    }
  }
`;

export const FOLLOW_STATE_QUERY = `
  query ProfilesStorefrontFollowState($userId: UUID!) {
    state: followState(userId: $userId) {
      userId
      following
      revision
    }
  }
`;

export const FOLLOW_MUTATION = `
  mutation ProfilesStorefrontFollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) {
    state: followUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) {
      userId
      following
      revision
    }
  }
`;

export const UNFOLLOW_MUTATION = `
  mutation ProfilesStorefrontUnfollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) {
    state: unfollowUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) {
      userId
      following
      revision
    }
  }
`;

export async function fetchProfileByHandle(
  graphql: GraphqlExecutor,
  handle: string,
  locale?: string | null,
  token?: string | null,
  tenantSlug?: string | null
): Promise<ProfilesStorefrontProfile | null> {
  const result = await graphql<{ profile: ProfilesStorefrontProfile | null }>({
    query: PROFILE_QUERY,
    variables: { handle, locale: locale ?? undefined },
    token: token ?? undefined,
    tenant: tenantSlug ?? undefined
  });

  if (result.errors?.length) {
    throw new Error(result.errors[0]?.message ?? 'Failed to fetch profile');
  }

  return result.data?.profile ?? null;
}

export async function fetchFollowState(
  graphql: GraphqlExecutor,
  userId: string,
  token?: string | null,
  tenantSlug?: string | null
): Promise<ProfilesStorefrontFollowState | null> {
  const result = await graphql<{ state: ProfilesStorefrontFollowState | null }>({
    query: FOLLOW_STATE_QUERY,
    variables: { userId },
    token: token ?? undefined,
    tenant: tenantSlug ?? undefined
  });

  if (result.errors?.length) {
    throw new Error(result.errors[0]?.message ?? 'Failed to fetch follow state');
  }

  return result.data?.state ?? null;
}

export async function setProfilesStorefrontFollow(
  graphql: GraphqlExecutor,
  command: SetProfilesStorefrontFollowCommand,
  token?: string | null,
  tenantSlug?: string | null
): Promise<ProfilesStorefrontFollowState> {
  const query = command.following ? FOLLOW_MUTATION : UNFOLLOW_MUTATION;
  const result = await graphql<{ state: ProfilesStorefrontFollowState }>({
    query,
    variables: {
      idempotencyKey: command.idempotencyKey,
      userId: command.userId,
      expectedRevision: command.expectedRevision ?? undefined
    },
    token: token ?? undefined,
    tenant: tenantSlug ?? undefined
  });

  if (result.errors?.length || !result.data?.state) {
    throw new Error(result.errors?.[0]?.message ?? 'Failed to update follow state');
  }

  return result.data.state;
}

export async function loadProfilesStorefrontPage(
  graphql: GraphqlExecutor,
  handle: string,
  locale?: string | null,
  token?: string | null,
  tenantSlug?: string | null,
  viewerUserId?: string | null
): Promise<ProfilesStorefrontPage> {
  const profile = await fetchProfileByHandle(graphql, handle, locale, token, tenantSlug);
  if (!profile) {
    return {
      profile: null,
      followState: null,
      viewerAuthenticated: Boolean(token),
      isSelf: false
    };
  }

  const isSelf = Boolean(viewerUserId && viewerUserId === profile.userId);
  let followState: ProfilesStorefrontFollowState | null = null;

  if (token && !isSelf) {
    followState = await fetchFollowState(graphql, profile.userId, token, tenantSlug).catch(() => null);
  }

  return {
    profile,
    followState,
    viewerAuthenticated: Boolean(token),
    isSelf
  };
}

export const PROFILE_LOCALE_SETTINGS_QUERY = `
  query MyProfileLocaleSettings {
    meProfile { userId tenantId preferredLocale }
  }
`;

export const PROFILE_LOCALE_SETTINGS_MUTATION = `
  mutation SaveMyProfileLocale($preferredLocale: String) {
    updateMyProfileLocale(preferredLocale: $preferredLocale) {
      userId tenantId preferredLocale
    }
  }
`;

export interface ProfileLocaleSettings {
  userId: string;
  tenantId: string;
  preferredLocale: string | null;
}

function readLocaleSettings(value: unknown): ProfileLocaleSettings {
  if (
    !value || typeof value !== 'object' ||
    !('userId' in value) || typeof value.userId !== 'string' || !value.userId ||
    !('tenantId' in value) || typeof value.tenantId !== 'string' || !value.tenantId ||
    !('preferredLocale' in value) ||
    (value.preferredLocale !== null && typeof value.preferredLocale !== 'string')
  ) {
    throw new Error('Unconfirmed profile settings');
  }
  return {
    userId: value.userId,
    tenantId: value.tenantId,
    preferredLocale: value.preferredLocale
  };
}

export async function fetchProfileLocaleSettings(
  graphql: GraphqlExecutor,
  token: string,
  tenant: string
): Promise<ProfileLocaleSettings | null> {
  const result = await graphql<{ meProfile: unknown }>({
    query: PROFILE_LOCALE_SETTINGS_QUERY,
    token,
    tenant
  });
  if (result.errors?.length) throw new Error('Profile settings are unavailable');
  if (result.data?.meProfile === null) return null;
  return readLocaleSettings(result.data?.meProfile);
}

export async function saveProfileLocaleSettings(
  graphql: GraphqlExecutor,
  token: string,
  tenant: string,
  expected: Pick<ProfileLocaleSettings, 'userId' | 'tenantId'>,
  preferredLocale: string | null
): Promise<ProfileLocaleSettings> {
  // A stale form must not change the newly signed-in account. Both requests
  // use the same server-held bearer and tenant, never browser identity hints.
  const current = await fetchProfileLocaleSettings(graphql, token, tenant);
  if (current?.userId !== expected.userId || current.tenantId !== expected.tenantId) {
    throw new Error('Profile owner changed');
  }
  const result = await graphql<{ updateMyProfileLocale: unknown }>({
    query: PROFILE_LOCALE_SETTINGS_MUTATION,
    variables: { preferredLocale },
    token,
    tenant
  });
  if (result.errors?.length) throw new Error('Profile locale could not be confirmed');
  const saved = readLocaleSettings(result.data?.updateMyProfileLocale);
  if (
    saved.userId !== expected.userId || saved.tenantId !== expected.tenantId ||
    (saved.preferredLocale === null) !== (preferredLocale === null)
  ) {
    throw new Error('Unconfirmed profile locale');
  }
  return saved;
}
