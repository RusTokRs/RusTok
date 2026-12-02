import { Suspense } from 'react';

import { SeoOperatorPanel } from '@/features/seo/components/seo-operator-panel';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: SEO control plane'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='SEO Control Plane'
      pageDescription='Operator-facing SEO index tracking, repair, and replay actions.'
    >
      <Suspense
        fallback={<div className='bg-muted h-64 animate-pulse rounded-xl' />}
      >
        <SeoOperatorPanel />
      </Suspense>
    </PageContainer>
  );
}
