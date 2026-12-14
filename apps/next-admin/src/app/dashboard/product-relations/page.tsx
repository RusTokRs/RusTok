/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { PageContainer } from '@/widgets/app-shell';
import {
  ProductRelations,
  ProductSelector
} from '@rustok/product-relations-admin';
import Link from 'next/link';

export const metadata = {
  title: 'RusTok Admin: Product Relations'
};

type PageProps = {
  searchParams: Promise<{
    productId?: string;
    q?: string;
  }>;
};

export default async function ProductRelationsRoute({
  searchParams
}: PageProps) {
  const { productId, q } = await searchParams;
  return (
    <PageContainer
      pageTitle='Product Relations'
      pageDescription='Merchandising associations, cross-sells, up-sells, accessories, and alternatives.'
    >
      {typeof productId === 'string' && productId ? (
        <div className='space-y-4'>
          <Link className='underline' href='/dashboard/product-relations'>
            Choose another product
          </Link>
          <ProductRelations productId={productId} />
        </div>
      ) : (
        <ProductSelector query={typeof q === 'string' ? q : ''} />
      )}
    </PageContainer>
  );
}
