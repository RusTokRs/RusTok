/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
import { updateProductDetail, deleteProductDetail } from '../api/products';
import { productWriteOutcome } from '../api/write-outcome';
import type { ProductSession } from './editor-commands';
import type { CatalogBatch, CatalogItem } from '../catalog-batch';

export function sendCatalogItem(
  session: ProductSession,
  batch: CatalogBatch,
  item: CatalogItem
) {
  return productWriteOutcome(async () => {
    if (
      batch.scope.tenantId !== session.tenantId ||
      batch.scope.actorId !== session.actorId
    )
      throw new Error('Product authentication context changed.');
    const opts = { ...session, locale: batch.locale };
    if (batch.operation === 'DELETE') {
      if ((await deleteProductDetail(opts, item.id, item.key)) !== true)
        throw new Error('Product deletion was not acknowledged.');
      return { id: item.id, revision: null };
    }
    const updated = await updateProductDetail(
      opts,
      item.id,
      { status: batch.operation, revision: null },
      item.key
    );
    if (
      updated.id !== item.id ||
      updated.status.toUpperCase() !== batch.operation
    )
      throw new Error('Product status was not acknowledged.');
    return { id: updated.id, revision: updated.revision };
  });
}
