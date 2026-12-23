import { PageContainer } from '@/widgets/app-shell';
import { WorkflowFormPage } from '@rustok/automation-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: New scenario'
};

export default function Page() {
  return (
    <PageContainer scrollable pageTitle='New scenario'>
      <Suspense fallback={<div>Loading...</div>}>
        <WorkflowFormPage />
      </Suspense>
    </PageContainer>
  );
}
