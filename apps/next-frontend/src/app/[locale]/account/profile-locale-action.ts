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
  saveProfileLocaleSettings,
  type ProfileLocaleActionState,
  type ProfileLocaleSettings
} from '@rustok/profiles-frontend';
import { getStorefrontTenantSlug } from '@/shared/api/modules';
import { ADMIN_TOKEN_KEY } from '@/shared/lib/auth';
import { storefrontGraphql } from '@/shared/lib/graphql.server';

export async function saveAccountProfileLocale(
  expected: Pick<ProfileLocaleSettings, 'userId' | 'tenantId'>,
  _previous: ProfileLocaleActionState,
  data: FormData
): Promise<ProfileLocaleActionState> {
  const values = data.getAll('preferredLocale');
  if (values.length !== 1 || typeof values[0] !== 'string') return { kind: 'invalid' };
  const locale = values[0].trim();
  if (locale.length > 32) return { kind: 'invalid' };

  const token = (await cookies()).get(ADMIN_TOKEN_KEY)?.value;
  const tenant = getStorefrontTenantSlug();
  if (!token || !tenant) return { kind: 'failed' };

  try {
    const saved = await saveProfileLocaleSettings(
      storefrontGraphql,
      token,
      tenant,
      expected,
      locale || null
    );
    return { kind: 'saved', locale: saved.preferredLocale };
  } catch {
    return { kind: 'failed' };
  }
}
