/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

'use server';

import { cookies } from 'next/headers';
import {
  acceptsProfileAvatarFile,
  fetchProfileAvatarSettings,
  isProfileMediaId,
  uploadProfileAvatarImage,
  saveProfileAvatarSettings,
  type ProfileAvatarActionState,
  type ProfileAvatarUploadState,
  type ProfileAvatarSettings
} from '@rustok/profiles-frontend';
import { getStorefrontTenantSlug } from '@/shared/api/modules';
import { ADMIN_TOKEN_KEY } from '@/shared/lib/auth';
import { defaultGraphqlBaseUrl } from '@/shared/lib/graphql';
import { storefrontGraphql } from '@/shared/lib/graphql.server';

export async function saveAccountProfileAvatar(
  expected: Pick<ProfileAvatarSettings, 'userId' | 'tenantId'>,
  _previous: ProfileAvatarActionState,
  data: FormData
): Promise<ProfileAvatarActionState> {
  const values = data.getAll('avatarMediaId');
  const value = values[0];
  if (values.length !== 1 || (value !== '' && !isProfileMediaId(value))) {
    return { kind: 'invalid' };
  }

  const token = (await cookies()).get(ADMIN_TOKEN_KEY)?.value;
  const tenant = getStorefrontTenantSlug();
  if (!token || !tenant) return { kind: 'failed' };

  try {
    const saved = await saveProfileAvatarSettings(storefrontGraphql, token, tenant, expected, value || null);
    return { kind: 'saved', avatarMediaId: saved.avatarMediaId };
  } catch {
    return { kind: 'failed' };
  }
}

export async function uploadAccountProfileAvatar(
  expected: Pick<ProfileAvatarSettings, 'userId' | 'tenantId'>,
  _previous: ProfileAvatarUploadState,
  data: FormData
): Promise<ProfileAvatarUploadState> {
  const values = data.getAll('file');
  const file = values[0];
  if (values.length !== 1 || !(file instanceof File) || !acceptsProfileAvatarFile(file)) {
    return { kind: 'invalid' };
  }

  const token = (await cookies()).get(ADMIN_TOKEN_KEY)?.value;
  const tenant = getStorefrontTenantSlug();
  if (!token || !tenant) return { kind: 'failed' };

  try {
    const current = await fetchProfileAvatarSettings(storefrontGraphql, token, tenant);
    if (!current || current.userId !== expected.userId || current.tenantId !== expected.tenantId) {
      return { kind: 'failed' };
    }
    const item = await uploadProfileAvatarImage(defaultGraphqlBaseUrl(), token, tenant, file);
    return { kind: 'uploaded', item };
  } catch {
    return { kind: 'failed' };
  }
}
