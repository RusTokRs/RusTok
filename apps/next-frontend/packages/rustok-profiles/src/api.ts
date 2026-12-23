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

export const PROFILE_AVATAR_QUERY = `
  query MyProfileAvatarSettings { meProfile { userId tenantId avatarMediaId } }
`;

export const PROFILE_AVATAR_CHOICES_QUERY = `
  query OwnProfileAvatarChoices { myMediaImages { id originalName } }
`;

export const PROFILE_AVATAR_MUTATION = `
  mutation SaveMyProfileAvatar($avatarMediaId: UUID) {
    updateMyProfileMedia(input: { avatarMediaId: $avatarMediaId }) {
      userId tenantId avatarMediaId
    }
  }
`;

export interface ProfileAvatarSettings {
  userId: string;
  tenantId: string;
  avatarMediaId: string | null;
}

export interface ProfileAvatarChoice {
  id: string;
  originalName: string;
}

export function isProfileMediaId(value: unknown): value is string {
  return typeof value === 'string'
    && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value)
    && value !== '00000000-0000-0000-0000-000000000000';
}

function readAvatarSettings(value: unknown): ProfileAvatarSettings {
  if (
    !value || typeof value !== 'object' ||
    !('userId' in value) || typeof value.userId !== 'string' || !value.userId ||
    !('tenantId' in value) || typeof value.tenantId !== 'string' || !value.tenantId ||
    !('avatarMediaId' in value) || (value.avatarMediaId !== null && !isProfileMediaId(value.avatarMediaId))
  ) {
    throw new Error('Unconfirmed profile avatar');
  }
  return { userId: value.userId, tenantId: value.tenantId, avatarMediaId: value.avatarMediaId };
}

export async function fetchProfileAvatarSettings(
  graphql: GraphqlExecutor, token: string, tenant: string
): Promise<ProfileAvatarSettings | null> {
  const result = await graphql<{ meProfile: unknown }>({
    query: PROFILE_AVATAR_QUERY, token, tenant
  });
  if (result.errors?.length) throw new Error('Profile avatar is unavailable');
  if (result.data?.meProfile === null) return null;
  return readAvatarSettings(result.data?.meProfile);
}

export async function fetchProfileAvatarChoices(
  graphql: GraphqlExecutor, token: string, tenant: string
): Promise<ProfileAvatarChoice[]> {
  const result = await graphql<{ myMediaImages: unknown }>({
    query: PROFILE_AVATAR_CHOICES_QUERY, token, tenant
  });
  const items = result.data?.myMediaImages;
  if (result.errors?.length || !Array.isArray(items) || items.length > 50) {
    throw new Error('Avatar choices are unavailable');
  }
  return items.map((item) => {
    if (!item || !isProfileMediaId(item.id) || typeof item.originalName !== 'string') {
      throw new Error('Avatar choices are unavailable');
    }
    return { id: item.id, originalName: item.originalName };
  });
}

export async function saveProfileAvatarSettings(
  graphql: GraphqlExecutor, token: string, tenant: string,
  expected: Pick<ProfileAvatarSettings, 'userId' | 'tenantId'>,
  avatarMediaId: string | null
): Promise<ProfileAvatarSettings> {
  const current = await fetchProfileAvatarSettings(graphql, token, tenant);
  if (!current || current.userId !== expected.userId || current.tenantId !== expected.tenantId) {
    throw new Error('Profile owner changed');
  }
  const result = await graphql<{ updateMyProfileMedia: unknown }>({
    query: PROFILE_AVATAR_MUTATION,
    variables: { avatarMediaId },
    token, tenant
  });
  if (result.errors?.length) throw new Error('Profile avatar could not be confirmed');
  const saved = readAvatarSettings(result.data?.updateMyProfileMedia);
  if (
    saved.userId !== expected.userId || saved.tenantId !== expected.tenantId ||
    saved.avatarMediaId !== avatarMediaId
  ) {
    throw new Error('Unconfirmed profile avatar');
  }
  return saved;
}

const PROFILE_IMAGE_UPLOAD_PATH = '/api/media/profile-images';

export function acceptsProfileAvatarFile(file: File): boolean {
  return file.size > 0 && file.size <= 512 * 1024
    && ['image/png', 'image/jpeg', 'image/webp'].includes(file.type);
}

export async function uploadProfileAvatarImage(
  baseUrl: string, token: string, tenant: string, file: File,
  trustedHostHeaders: Record<string, string> = {}
): Promise<ProfileAvatarChoice> {
  const headers = new Headers(trustedHostHeaders);
  headers.set('Authorization', 'Bearer ' + token);
  headers.set('X-Tenant-Slug', tenant);
  const data = new FormData();
  data.append('file', file, file.name);
  const response = await fetch(new URL(PROFILE_IMAGE_UPLOAD_PATH, baseUrl), {
    method: 'POST',
    headers,
    body: data,
    redirect: 'error',
    cache: 'no-store',
    signal: AbortSignal.timeout(15_000)
  });
  if (response.status !== 201) throw new Error('Avatar image upload could not be confirmed');
  const item: unknown = await response.json();
  if (!item || typeof item !== 'object' ||
      !('id' in item) || !isProfileMediaId(item.id) ||
      !('original_name' in item) || typeof item.original_name !== 'string' || !item.original_name.trim()) {
    throw new Error('Invalid avatar image receipt');
  }
  return { id: item.id, originalName: item.original_name };
}
