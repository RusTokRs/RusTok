import { PageContainer } from '@/widgets/app-shell';
import { EventsPage } from '@rustok/events-admin';
import { Suspense } from 'react';
import { getTranslations } from '@rustok/next-fluent/server';

export async function generateMetadata() {
  const t = await getTranslations('events');
  return { title: `Dashboard: ${t('title')}` };
}

export default async function Page() {
  const t = await getTranslations('events');

  return (
    <PageContainer
      scrollable
      pageTitle={t('title')}
      pageDescription={t('subtitle')}
    >
      <Suspense
        fallback={<div className='bg-muted h-64 animate-pulse rounded-xl' />}
      >
        <EventsPage
          errorMessage={t('error')}
        />
      </Suspense>
    </PageContainer>
  );
}
