import { PageContainer } from '@/widgets/app-shell';
import { AutomationPage } from '@rustok/automation-admin';
import { Suspense } from 'react';

export const metadata = { title: 'Dashboard: Automation Templates' };

export default function Page() {
  return (
    <PageContainer scrollable pageTitle='Automation Templates'>
      <Suspense fallback={<p role='status'>Loading templates…</p>}>
        <AutomationPage templatesOnly />
      </Suspense>
    </PageContainer>
  );
}
