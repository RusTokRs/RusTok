/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { Suspense } from 'react';
import { PageContainer } from '@/widgets/app-shell';
import { BundlesPage } from '@rustok/product-bundles-admin';

export const metadata = {
  title: 'RusTok Admin: Product Bundles'
};

type PageProps = {
  searchParams: Promise<{
    search?: string;
    status?: string;
    bundleType?: string;
    page?: string;
  }>;
};

export default async function ProductBundlesRoute({ searchParams }: PageProps) {
  const { search, status, bundleType, page } = await searchParams;
  const requestedPage = Number(page);
  const currentPage =
    Number.isSafeInteger(requestedPage) && requestedPage > 0
      ? requestedPage
      : 1;

  return (
    <PageContainer
      pageTitle='Product Bundles & Kits'
      pageDescription='Manage fixed product bundles, configurable kits, and package discounts across the catalog.'
    >
      <Suspense fallback={<p role='status'>Loading bundles…</p>}>
        <BundlesPage
          search={search}
          status={status}
          bundleType={bundleType}
          page={currentPage}
        />
      </Suspense>
    </PageContainer>
  );
}
