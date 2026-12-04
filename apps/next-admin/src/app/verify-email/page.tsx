import { auth } from '@/auth';
import VerifyEmailView from '@/features/auth/components/verify-email-view';

export const dynamic = 'force-dynamic';

export default async function VerifyEmailPage() {
  const session = await auth();

  return (
    <VerifyEmailView
      initialTenantSlug={session?.user.tenantSlug ?? 'demo'}
      initialEmail={session?.user.email ?? ''}
      requiresVerification={session?.user.emailVerificationRequired ?? false}
      sessionId={session?.user.rustokSessionId ?? null}
    />
  );
}
