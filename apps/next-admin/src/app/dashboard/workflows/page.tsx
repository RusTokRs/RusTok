import { PageContainer } from '@/widgets/app-shell';
import { WorkflowsPage } from '@rustok/workflow-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Workflows'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='Workflows'
      pageDescription='Inspect process definitions and executions'
    >
      <Suspense fallback={<div>Loading workflows...</div>}>
        <WorkflowsPage />
      </Suspense>
    </PageContainer>
  );
}
