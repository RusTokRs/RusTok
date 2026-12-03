import { Suspense } from 'react';

import { AiAdminClient } from '@/modules/ai-admin-client';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: AI Diagnostics'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='AI Diagnostics'
      pageDescription='Inspect router decisions, run health, execution targets and AI runtime diagnostics'
    >
      <Suspense fallback={<div>Loading AI diagnostics...</div>}>
        <AiAdminClient
          section='diagnostics'
        />
      </Suspense>
    </PageContainer>
  );
}
