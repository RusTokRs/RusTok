'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { adminSignInHref } from '@/shared/api/auth-session';
import { Alert, AlertDescription, AlertTitle } from '@/shared/ui/shadcn/alert';
import { Button } from '@/shared/ui/shadcn/button';

export function DashboardSignInRequired() {
  const t = useTranslations('auth');

  function signInAgain() {
    // Read the live location so filters and the client-only fragment survive.
    // Start a fresh document rather than reusing the previous session's route.
    const { pathname, search, hash } = window.location;
    window.location.assign(adminSignInHref(pathname + search + hash));
  }

  return (
    <div className="mx-auto w-full max-w-lg space-y-4 p-6">
      <Alert>
        <AlertTitle>{t('resumeTitle')}</AlertTitle>
        <AlertDescription>{t('resumeDescription')}</AlertDescription>
      </Alert>
      <Button type="button" onClick={signInAgain}>
        {t('resumeAction')}
      </Button>
    </div>
  );
}
