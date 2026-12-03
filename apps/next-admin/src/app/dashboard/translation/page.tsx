import { Suspense } from 'react';

import { TranslationAdminClient } from '@/modules/translation-admin-client';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: Translation'
};

export default function TranslationPage() {

  return (
    <PageContainer
      scrollable
      pageTitle='Translation'
      pageDescription='Manage exact-locale coverage, policy, inventory, and reviewed translation workflow'
    >
      <Suspense fallback={<div>Loading Translation control plane...</div>}>
        <TranslationAdminClient />
      </Suspense>
    </PageContainer>
  );
}
