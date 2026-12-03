import { PageContainer } from '@/widgets/app-shell';
import { FormsPage } from '@rustok/forms-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Form submissions'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='Form submissions'
      pageDescription='Forms inbox'
    >
      <Suspense fallback={<p>Loading submissions…</p>}>
        <FormsPage />
      </Suspense>
    </PageContainer>
  );
}
