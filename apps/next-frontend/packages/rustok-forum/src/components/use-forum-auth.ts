'use client';

import { useMemo } from 'react';
import { useStorefrontAuth } from '@/shared/lib/auth-session';
import type { AuthSession } from '@/shared/lib/auth';

/** Adapt the host observation, not another cookie subscription. Refused
 * credentials may never authorize private forum reads or draft writes. Public
 * reads retain their existing anonymous route scope, without a bearer. */
export function useForumAuth(tenantSlug?: string | null): AuthSession | null {
  const auth = useStorefrontAuth();
  return useMemo(() => {
    if (auth.pending) return null;
    if (!auth.ready || !tenantSlug || tenantSlug !== auth.tenantSlug) {
      return { token: '', tenant: '' };
    }
    return { token: auth.token ?? '', tenant: tenantSlug };
  }, [auth, tenantSlug]);
}
