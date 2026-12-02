import { PageContainer } from '@/widgets/app-shell';
import { WorkflowFormPage } from '@rustok/workflow-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Edit Workflow'
};

interface PageProps {
  params: Promise<{ workflowId: string }>;
}

export default async function Page({ params }: PageProps) {
  const { workflowId } = await params;


  return (
    <PageContainer scrollable pageTitle='Edit Workflow'>
      <Suspense fallback={<div>Loading...</div>}>
        <WorkflowFormPage workflowId={workflowId} />
      </Suspense>
    </PageContainer>
  );
}
