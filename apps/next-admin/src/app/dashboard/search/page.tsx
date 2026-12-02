import { Suspense } from 'react';
import { getLocale } from '@rustok/next-fluent/server';

import { SearchAdminClient } from '@/modules/search-admin-client';
import { PageContainer } from '@/widgets/app-shell';
export const metadata = {
  title: 'Dashboard: Search'
};

type PageProps = {
  searchParams?: Promise<{
    q?: string;
  }>;
};

export default async function Page({ searchParams }: PageProps) {
  const locale = await getLocale();
  const resolvedSearchParams = (await searchParams) ?? {};
  const initialQuery =
    typeof resolvedSearchParams.q === 'string' ? resolvedSearchParams.q : '';

  return (
    <PageContainer
      scrollable
      pageTitle='Search'
      pageDescription='Inspect search diagnostics, queue rebuilds, and run PostgreSQL FTS previews'
    >
      <Suspense fallback={<div>Loading search control plane...</div>}>
        <SearchAdminClient
          locale={locale}
          initialQuery={initialQuery}
          initialTab={initialQuery ? 'playground' : 'overview'}
        />
      </Suspense>
    </PageContainer>
  );
}
