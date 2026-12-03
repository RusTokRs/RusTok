import { PageContainer } from '@/widgets/app-shell';
import { WorkflowFormPage } from '@rustok/workflow-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: New Workflow'
};

export default function Page() {

  return (
    <PageContainer scrollable pageTitle='New Workflow'>
      <Suspense fallback={<div>Loading...</div>}>
        <WorkflowFormPage />
      </Suspense>
    </PageContainer>
  );
}
