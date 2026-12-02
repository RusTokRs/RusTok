import { PageContainer } from '@/widgets/app-shell';
import { Button } from '@/shared/ui/shadcn/button';
import { WorkflowsPage } from '@rustok/workflow-admin';
import Link from 'next/link';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Workflows'
};

export default function Page() {

  return (
    <PageContainer
      scrollable
      pageTitle='Workflows'
      pageDescription='Manage automated workflows'
      pageHeaderAction={
        <Button asChild>
          <Link href='/dashboard/workflows/new'>New Workflow</Link>
        </Button>
      }
    >
      <Suspense fallback={<div>Loading workflows...</div>}>
        <WorkflowsPage />
      </Suspense>
    </PageContainer>
  );
}
