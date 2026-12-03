import { PageContainer } from '@/widgets/app-shell';
import { WorkflowDetailPage } from '@rustok/workflow-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Workflow Detail'
};

interface PageProps {
  params: Promise<{ workflowId: string }>;
}

export default async function Page({ params }: PageProps) {
  const { workflowId } = await params;

  return (
    <PageContainer scrollable pageTitle='Workflow'>
      <Suspense fallback={<div>Loading workflow...</div>}>
        <WorkflowDetailPage
          id={workflowId}
        />
      </Suspense>
    </PageContainer>
  );
}
