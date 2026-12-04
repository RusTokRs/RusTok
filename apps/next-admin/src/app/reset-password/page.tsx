import { Suspense } from 'react';

import ResetPasswordView from '@/features/auth/components/reset-password-view';

export const dynamic = 'force-dynamic';

export default function ResetPasswordPage() {
  return (
    <Suspense fallback={<main className='min-h-screen' />}>
      <ResetPasswordView />
    </Suspense>
  );
}
