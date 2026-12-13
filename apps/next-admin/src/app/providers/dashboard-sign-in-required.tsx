'use client';

import { useTranslations } from '@rustok/next-fluent/client';
import { adminSignInHref } from '@/shared/api/auth-session';
import { Alert, AlertDescription, AlertTitle } from '@/shared/ui/shadcn/alert';
import { Button } from '@/shared/ui/shadcn/button';

export function DashboardSignInRequired({
  sessionChanged = false
}: {
  sessionChanged?: boolean;
}) {
  const t = useTranslations('auth');

  function continueInNewDocument() {
    if (sessionChanged) {
      // Repeat only the document navigation, never the rejected action.
      window.location.reload();
      return;
    }
    // Read the live location so filters and the client-only fragment survive.
    // Start a fresh document rather than reusing the previous session's route.
    const { pathname, search, hash } = window.location;
    window.location.assign(adminSignInHref(pathname + search + hash));
  }

  return (
    <div className='mx-auto w-full max-w-lg space-y-4 p-6'>
      <Alert>
        <AlertTitle>
          {t(sessionChanged ? 'sessionChangedTitle' : 'resumeTitle')}
        </AlertTitle>
        <AlertDescription>
          {t(
            sessionChanged ? 'sessionChangedDescription' : 'resumeDescription'
          )}
        </AlertDescription>
      </Alert>
      <Button type='button' onClick={continueInNewDocument}>
        {t(sessionChanged ? 'sessionChangedAction' : 'resumeAction')}
      </Button>
    </div>
  );
}
