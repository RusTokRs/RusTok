import { PageContainer } from '@/widgets/app-shell';
import { Button } from '@/shared/ui/shadcn/button';
import { AutomationPage } from '@rustok/automation-admin';
import Link from 'next/link';
import { Suspense } from 'react';

export const metadata = {
  title: 'Dashboard: Automation'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='Automation'
      pageDescription='Manage scenarios and templates'
      pageHeaderAction={
        <Button asChild>
          <Link href='/dashboard/automation/new'>New scenario</Link>
        </Button>
      }
    >
      <Suspense fallback={<div>Loading scenarios...</div>}>
        <AutomationPage />
      </Suspense>
    </PageContainer>
  );
}
