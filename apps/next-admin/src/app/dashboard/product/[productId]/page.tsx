/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import {
  PRODUCT_EDITOR_INTENT_QUERY_KEY,
  PRODUCT_VARIANT_INTENT_QUERY_KEY
} from '@rustok/product-admin';
import { getLocale } from '@rustok/next-fluent/server';
import { ProductEditorClient } from '@/modules/product-editor-client';

export const metadata = {
  title: 'RusTok Admin: Product Editor'
};

type PageProps = {
  params: Promise<{ productId: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
};

export default async function ProductDetailPage({
  params,
  searchParams
}: PageProps) {
  const [{ productId }, query, locale] = await Promise.all([
    params,
    searchParams,
    getLocale()
  ]);
  return (
    <ProductEditorClient
      productId={productId}
      editorIntent={query[PRODUCT_EDITOR_INTENT_QUERY_KEY]}
      variantIntent={query[PRODUCT_VARIANT_INTENT_QUERY_KEY]}
      locale={locale}
    />
  );
}
