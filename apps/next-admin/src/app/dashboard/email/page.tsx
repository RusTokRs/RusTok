import { PageContainer } from '@/widgets/app-shell';
import { EmailSettingsPage } from '@rustok/email-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Email Settings'
};

export default function Page() {

  return (
    <PageContainer
      scrollable
      pageTitle='Email Settings'
      pageDescription='Configure email delivery and SMTP settings'
    >
      <Suspense
        fallback={<div className='bg-muted h-64 animate-pulse rounded-xl' />}
      >
        <EmailSettingsPage />
      </Suspense>
    </PageContainer>
  );
}
