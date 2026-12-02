import { PageContainer } from '@/widgets/app-shell';
import { CachePage } from '@rustok/cache-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Cache'
};

export default function Page() {

  return (
    <PageContainer
      scrollable
      pageTitle='Cache'
      pageDescription='Cache backend health and configuration'
    >
      <Suspense
        fallback={<div className='bg-muted h-40 animate-pulse rounded-xl' />}
      >
        <CachePage />
      </Suspense>
    </PageContainer>
  );
}
