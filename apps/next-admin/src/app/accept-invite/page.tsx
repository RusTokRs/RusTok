import type { Metadata } from 'next';
import { Suspense } from 'react';

import { AcceptInviteView } from '@rustok/auth-admin';

export const dynamic = 'force-dynamic';
export const metadata: Metadata = { referrer: 'no-referrer' };

export default function AcceptInvitePage() {
  return (
    <Suspense fallback={<main className='min-h-screen' />}>
      <AcceptInviteView />
    </Suspense>
  );
}
