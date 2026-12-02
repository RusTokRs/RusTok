import { Suspense } from 'react';

import { AiAdminClient } from '@/modules/ai-admin-client';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: AI'
};

export default function Page() {
  return (
    <PageContainer
      scrollable
      pageTitle='AI'
      pageDescription='Manage providers, tool policies, operator chat sessions and approval gates'
    >
      <Suspense fallback={<div>Loading AI control plane...</div>}>
        <AiAdminClient
          section='overview'
        />
      </Suspense>
    </PageContainer>
  );
}
