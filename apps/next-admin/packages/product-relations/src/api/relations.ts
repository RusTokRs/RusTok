/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { graphqlRequest, type GqlOpts } from '@/lib/graphql';
import {
  requireOwnerResult,
  requireOwnerWriteConfirmation
} from '@/shared/api/owner-write-confirmation';
import type {
  ProductRelation,
  ProductRelationType,
  AddProductRelationInput
} from './types';

export const FETCH_RELATIONS_QUERY = `
query ProductAdminProductRelations($productId: UUID!, $relationType: GqlRelationType) {
  productRelations(productId: $productId, relationType: $relationType) {
    id
    productId
    relatedProductId
    relationType
    position
    metadata
    createdAt
    updatedAt
  }
}
`;

export const ADD_RELATION_MUTATION = `
mutation ProductAdminAddRelation($idempotencyKey: String!, $input: AddProductRelationInput!) {
  addProductRelation(idempotencyKey: $idempotencyKey, input: $input) {
    id
    productId
    relatedProductId
    relationType
    position
    metadata
    createdAt
    updatedAt
  }
}
`;

export const REMOVE_RELATION_MUTATION = `
mutation ProductAdminRemoveRelation($idempotencyKey: String!, $id: UUID!) {
  removeProductRelation(idempotencyKey: $idempotencyKey, id: $id)
}
`;

export const REORDER_RELATIONS_MUTATION = `
mutation ProductAdminReorderRelations($idempotencyKey: String!, $productId: UUID!, $relationType: GqlRelationType!, $orderedRelationIds: [UUID!]!) {
  reorderProductRelations(idempotencyKey: $idempotencyKey, productId: $productId, relationType: $relationType, orderedRelationIds: $orderedRelationIds) {
    id
    productId
    relatedProductId
    relationType
    position
    metadata
    createdAt
    updatedAt
  }
}
`;

export async function fetchProductRelations(
  opts: GqlOpts,
  productId: string,
  relationType?: ProductRelationType
): Promise<ProductRelation[]> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug) {
    throw new Error('Unauthorized');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { productId: string; relationType?: ProductRelationType },
    { productRelations: ProductRelation[] }
  >(
    FETCH_RELATIONS_QUERY,
    {
      productId,
      relationType: relationType || undefined
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return data.productRelations || [];
}

/**
 * Pass the same `idempotencyKey` again when retrying an uncertain request.
 */
export async function addProductRelation(
  opts: GqlOpts,
  input: AddProductRelationInput,
  idempotencyKey = crypto.randomUUID()
): Promise<ProductRelation> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug) {
    throw new Error('Unauthorized');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { idempotencyKey: string; input: AddProductRelationInput },
    { addProductRelation: ProductRelation }
  >(
    ADD_RELATION_MUTATION,
    { idempotencyKey, input },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return requireOwnerResult(
    data.addProductRelation,
    'Product relation creation'
  );
}

/**
 * Pass the same `idempotencyKey` again when retrying an uncertain request.
 */
export async function removeProductRelation(
  opts: GqlOpts,
  id: string,
  idempotencyKey = crypto.randomUUID()
): Promise<boolean> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug) {
    throw new Error('Unauthorized');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    { idempotencyKey: string; id: string },
    { removeProductRelation: boolean }
  >(
    REMOVE_RELATION_MUTATION,
    { idempotencyKey, id },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  return requireOwnerWriteConfirmation(
    data.removeProductRelation,
    'Product relation removal'
  );
}

/**
 * Pass the same `idempotencyKey` again when retrying an uncertain request.
 */
export async function reorderProductRelations(
  opts: GqlOpts,
  productId: string,
  relationType: ProductRelationType,
  orderedRelationIds: string[],
  idempotencyKey = crypto.randomUUID()
): Promise<ProductRelation[]> {
  if ((!opts.token && !opts.expectedSessionId) || !opts.tenantSlug) {
    throw new Error('Unauthorized');
  }

  const executor = opts.graphql ?? graphqlRequest;
  const data = await executor<
    {
      idempotencyKey: string;
      productId: string;
      relationType: ProductRelationType;
      orderedRelationIds: string[];
    },
    { reorderProductRelations: ProductRelation[] }
  >(
    REORDER_RELATIONS_MUTATION,
    {
      idempotencyKey,
      productId,
      relationType,
      orderedRelationIds
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );

  const result = requireOwnerResult(
    data.reorderProductRelations,
    'Product relation reorder'
  );
  const expectedIds = new Set(orderedRelationIds);
  const actualIds = new Set(result.map((relation) => relation.id));
  if (
    expectedIds.size !== orderedRelationIds.length ||
    actualIds.size !== expectedIds.size ||
    [...expectedIds].some((id) => !actualIds.has(id))
  ) {
    throw new Error('Product relation reorder returned an incomplete result');
  }
  return result;
}
