import { Suspense } from 'react';
import { getTranslations } from '@rustok/next-fluent/server';
import { ModulesWorkspace } from '@/features/modules/components/modules-workspace';
import { PageContainer } from '@/widgets/app-shell';

export const metadata = {
  title: 'Dashboard: Modules'
};

export default async function Page() {
  const t = await getTranslations('modules');
  return (
    <PageContainer
      scrollable
      pageTitle={t('title')}
      pageDescription={t('subtitle')}
    >
      <Suspense fallback={<div>Loading modules...</div>}>
        <ModulesWorkspace />
      </Suspense>
    </PageContainer>
  );
}
