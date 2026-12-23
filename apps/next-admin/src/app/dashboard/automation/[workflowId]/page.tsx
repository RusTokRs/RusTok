import { PageContainer } from '@/widgets/app-shell';
import { WorkflowFormPage } from '@rustok/automation-admin';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Edit scenario'
};

interface PageProps {
  params: Promise<{ workflowId: string }>;
}

export default async function Page({ params }: PageProps) {
  const { workflowId } = await params;

  return (
    <PageContainer scrollable pageTitle='Edit scenario'>
      <Suspense fallback={<div>Loading...</div>}>
        <WorkflowFormPage workflowId={workflowId} />
      </Suspense>
    </PageContainer>
  );
}
