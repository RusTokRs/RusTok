import type { Metadata } from 'next';
import { Suspense } from 'react';
import { auth } from '@/auth';
import VerifyEmailView from '@/features/auth/components/verify-email-view';

export const dynamic = 'force-dynamic';
export const metadata: Metadata = { referrer: 'no-referrer' };

export default async function VerifyEmailPage() {
  const session = await auth();

  return (
    <Suspense fallback={<main className='min-h-screen' />}>
      <VerifyEmailView
        initialTenantSlug={session?.user.tenantSlug ?? 'demo'}
        initialEmail={session?.user.email ?? ''}
        requiresVerification={session?.user.emailVerificationRequired ?? false}
        sessionId={session?.user.rustokSessionId ?? null}
      />
    </Suspense>
  );
}
