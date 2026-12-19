import { graphqlRequest } from '@/shared/api/graphql';
import type { GqlOpts } from './types';

interface CategoryImageSnapshot {
  categoryId: string;
  imageMediaId: string | null;
  revision: string;
}

const fields = 'categoryId imageMediaId revision';

function request<V, T>(opts: GqlOpts, query: string, variables: V) {
  if (!opts.tenantId || !opts.tenantSlug || !opts.expectedSessionId) {
    throw new Error('An authenticated category workspace is required.');
  }
  const execute = opts.graphql ?? graphqlRequest;
  return execute<V, T>(query, variables, undefined, opts.tenantSlug, {
    tenantId: opts.tenantId,
    expectedSessionId: opts.expectedSessionId,
    locale: opts.locale
  });
}

export async function getCategoryImagePermissions(opts: GqlOpts) {
  const { me } = await request<undefined, { me: { permissions: string[] } }>(
    opts,
    'query CategoryImagePermissions { me { permissions } }',
    undefined
  );
  const permissions = new Set(
    me.permissions.map((claim) => claim.trim().toLowerCase())
  );
  const has = (resource: string, operation: string) =>
    permissions.has('*') ||
    permissions.has('*:*') ||
    permissions.has(resource + ':*') ||
    permissions.has(resource + ':manage') ||
    permissions.has(resource + ':' + operation);
  const manage =
    has('products', 'manage') &&
    has('taxonomy', 'read') &&
    has('taxonomy', 'update');
  const preview = manage && has('media', 'read');
  return { manage, preview, choose: preview && has('media', 'list') };
}

function validate(snapshot: CategoryImageSnapshot, categoryId: string) {
  if (
    !snapshot ||
    snapshot.categoryId !== categoryId ||
    !/^(0|[1-9][0-9]*)$/.test(snapshot.revision)
  ) {
    throw new Error('Unexpected category image response.');
  }
  return snapshot;
}

export async function getCategoryImage(
  opts: GqlOpts,
  locale: string,
  categoryId: string
) {
  const { productCategoryImage } = await request<
    { locale: string; categoryId: string },
    { productCategoryImage: CategoryImageSnapshot }
  >(
    opts,
    `query ProductCategoryImage($locale: String!, $categoryId: UUID!) {
    productCategoryImage(locale: $locale, categoryId: $categoryId) { ${fields} }
  }`,
    { locale, categoryId }
  );
  return validate(productCategoryImage, categoryId);
}

export async function setCategoryImage(
  opts: GqlOpts,
  locale: string,
  categoryId: string,
  expectedRevision: string,
  imageMediaId: string | null
) {
  const { setProductCategoryImage } = await request<
    {
      locale: string;
      categoryId: string;
      expectedRevision: string;
      imageMediaId: string | null;
    },
    { setProductCategoryImage: CategoryImageSnapshot }
  >(
    opts,
    `mutation SetProductCategoryImage($locale: String!, $categoryId: UUID!, $expectedRevision: String!, $imageMediaId: UUID) {
    setProductCategoryImage(locale: $locale, categoryId: $categoryId, expectedRevision: $expectedRevision, imageMediaId: $imageMediaId) { ${fields} }
  }`,
    { locale, categoryId, expectedRevision, imageMediaId }
  );
  const confirmed = validate(setProductCategoryImage, categoryId);
  if (confirmed.imageMediaId !== imageMediaId)
    throw new Error('Unconfirmed category image change.');
  return confirmed;
}
