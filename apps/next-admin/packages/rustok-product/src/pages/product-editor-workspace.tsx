/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

'use client';

import { useCallback, useMemo } from 'react';
import { PageContainer } from '@/widgets/app-shell';
import { fetchSiteLanguageSelection } from '@/shared/api/site-languages-api';
import { useAdminQuery } from '@/shared/hooks/use-admin-query';
import { useDashboardSessionScope } from '@/shared/hooks/use-dashboard-session-scope';
import { useEnabledModulesContext } from '@/shared/lib/enabled-modules-context';
import {
  fetchProductDetail,
  fetchProductAttributeValues
} from '../api/products';
import { fetchProductRelations } from '@rustok/product-relations-admin/api';
import { fetchProductBundles } from '@rustok/product-bundles-admin/api';
import {
  listCatalogCategories,
  getCategoryEffectiveForm
} from '../api/categories';
import { listBrands } from '@rustok/brand-admin/api';
import { isProductEditorIntent } from '../write-journal';
import {
  productEditorCommands,
  type ProductSession
} from '../transport/editor-commands';
import type { ProductMediaLibraryItem } from '../components/products/product-media-card';
import { ProductEditorPage } from './product-editor-page';

interface WorkspaceProps {
  productId: string;
  editorIntent?: string | string[];
  variantIntent?: string | string[];
  locale: string;
  loadMediaLibrary?: (
    session: ProductSession
  ) => Promise<ProductMediaLibraryItem[]>;
}

interface CatalogOwnerAvailability {
  brand: boolean;
  bundles: boolean;
  relations: boolean;
}

async function loadEditor(
  session: ProductSession,
  productId: string,
  availability: CatalogOwnerAvailability
) {
  const { locale } = session;
  const isNew = productId === 'new';
  const [categoriesResult, brandsResult, productResult, languagesResult] =
    await Promise.allSettled([
      listCatalogCategories(session, locale),
      availability.brand ? listBrands(session, undefined, locale) : null,
      isNew ? null : fetchProductDetail(session, productId, locale),
      fetchSiteLanguageSelection(session)
    ]);
  const categories =
    categoriesResult.status === 'fulfilled' ? categoriesResult.value : [];
  const brands =
    brandsResult.status === 'fulfilled' ? brandsResult.value?.items : undefined;
  const product =
    productResult.status === 'fulfilled' ? productResult.value : null;
  const languageSelection =
    languagesResult.status === 'fulfilled' ? languagesResult.value : null;
  // The initial editor selection and all editable values must use the same enabled site locale.
  const initialEditorLocale = languageSelection?.enabledLanguages.some(
    (entry) => entry.locale === locale
  )
    ? locale
    : (languageSelection?.defaultLocale ?? '');
  const warnings: string[] = [];
  if (categoriesResult.status === 'rejected')
    warnings.push('Product categories could not be loaded.');
  if (brandsResult.status === 'rejected')
    warnings.push('The brand directory could not be loaded.');
  if (productResult.status === 'rejected')
    warnings.push('Product data could not be loaded.');

  const [effectiveForm, attributeValues, relations, bundles] = product
    ? await Promise.allSettled([
        product.primaryCategoryId && initialEditorLocale
          ? getCategoryEffectiveForm(
              session,
              product.primaryCategoryId,
              initialEditorLocale
            )
          : null,
        initialEditorLocale
          ? fetchProductAttributeValues(session, productId, initialEditorLocale)
          : [],
        availability.relations
          ? fetchProductRelations(session, productId)
          : null,
        availability.bundles
          ? fetchProductBundles(session, productId, locale)
          : null
      ])
    : [];
  if (effectiveForm?.status === 'rejected')
    warnings.push('The category form could not be loaded.');
  if (attributeValues?.status === 'rejected')
    warnings.push('Attribute values could not be loaded.');
  if (relations?.status === 'rejected')
    warnings.push('Product relations could not be loaded.');
  if (bundles?.status === 'rejected')
    warnings.push('Product bundles could not be loaded.');
  return {
    categories,
    brands,
    product,
    effectiveForm,
    attributeValues,
    relations,
    bundles,
    warnings,
    languageSelection,
    initialEditorLocale,
    productReadFailed: productResult.status === 'rejected'
  };
}

export function ProductEditorWorkspace({
  productId,
  editorIntent,
  variantIntent,
  locale,
  loadMediaLibrary
}: WorkspaceProps) {
  const { scope, graphqlScope, loading } = useDashboardSessionScope();
  const { enabledModules } = useEnabledModulesContext();
  const availability = useMemo(
    () => ({
      brand: enabledModules.includes('brand'),
      bundles: enabledModules.includes('product_bundles'),
      relations: enabledModules.includes('product_relations')
    }),
    [enabledModules]
  );
  const session = useMemo(
    () =>
      scope && graphqlScope
        ? { ...graphqlScope, actorId: scope.actorId, locale }
        : null,
    [scope, graphqlScope, locale]
  );
  const load = useCallback(async () => {
    if (!session) throw new Error('Sign in to manage products.');
    return loadEditor(session, productId, availability);
  }, [session, productId, availability]);
  const { result, reload } = useAdminQuery(load);
  const commands = useMemo(
    () => (session ? productEditorCommands(session, reload) : null),
    [session, reload]
  );
  const handleListMedia = useCallback(
    () =>
      loadMediaLibrary && session
        ? loadMediaLibrary(session)
        : Promise.resolve([]),
    [loadMediaLibrary, session]
  );
  if (loading || result.status === 'loading')
    return <p role='status'>Loading product…</p>;
  if (result.status === 'error') return <p role='alert'>{result.message}</p>;
  if (!session || !commands) return null;
  const isNew = productId === 'new';
  const hasProductRecovery = isProductEditorIntent(editorIntent);
  const hasVariantRecovery = isProductEditorIntent(variantIntent);
  const writeScope = { tenantId: session.tenantId, actorId: session.actorId };
  const editorKey = JSON.stringify([
    session.expectedSessionId,
    productId,
    editorIntent ?? null,
    variantIntent ?? null
  ]);
  const {
    categories,
    brands,
    product,
    productReadFailed,
    warnings,
    languageSelection,
    initialEditorLocale
  } = result.data;
  if (!languageSelection && (isNew || product)) {
    return (
      <p role='alert'>
        Site languages could not be loaded. Product editing is unavailable.
      </p>
    );
  }
  const {
    saveProductAction,
    changeProductStatusAction,
    deleteProductAction,
    addVariantAction,
    updateVariantAction,
    deleteVariantAction,
    previewVariantAxesAction,
    setVariantAxesAction,
    addImageAction,
    deleteImageAction,
    updateImageAction,
    reorderImagesAction,
    fetchEffectiveFormAction,
    createSharedAxisOptionAction,
    fetchProductAttributeValuesAction,
    addProductRelationAction,
    removeProductRelationAction,
    reorderProductRelationsAction,
    searchProductsAction,
    fetchActivePriceListsAction,
    upsertVariantPriceAction,
    previewVariantDiscountAction,
    applyVariantDiscountAction,
    createBundleAction,
    updateBundleAction,
    addBundleItemAction,
    removeBundleItemAction
  } = commands;

  if (isNew) {
    return (
      <PageContainer
        pageTitle='Create Product'
        pageDescription='Configure catalog product entity, primary category, pricing, and specifications.'
      >
        {warnings.length > 0 && <p role='alert'>{warnings.join(' ')}</p>}
        <ProductEditorPage
          key={editorKey}
          resourceId={productId}
          writeScope={writeScope}
          languageSelection={languageSelection}
          initialEditorLocale={initialEditorLocale}
          isNew={true}
          categories={categories}
          brands={availability.brand ? brands : undefined}
          onSaveProduct={saveProductAction}
          onChangeStatus={changeProductStatusAction}
          fetchEffectiveForm={fetchEffectiveFormAction}
          onCreateSharedAxisOption={createSharedAxisOptionAction}
          fetchAttributeValues={fetchProductAttributeValuesAction}
        />
      </PageContainer>
    );
  }

  if (!product) {
    if (!hasProductRecovery && !hasVariantRecovery) {
      return (
        <p role='alert'>
          {productReadFailed
            ? 'Product data could not be loaded.'
            : 'Product not found.'}
        </p>
      );
    }
    // A delete may have committed before its response was lost. Do not hide the
    // caller's durable recovery behind a read-side 404; no editable draft here.
    return (
      <PageContainer pageTitle='Recover Product operation'>
        {productReadFailed && (
          <p role='alert'>Product data could not be loaded.</p>
        )}
        <ProductEditorPage
          key={editorKey}
          resourceId={productId}
          writeScope={writeScope}
          languageSelection={languageSelection}
          initialEditorLocale={initialEditorLocale}
          recoveryOnly
          variantRecoveryOnly={!hasProductRecovery && hasVariantRecovery}
          categories={[]}
          onSaveProduct={saveProductAction}
          onChangeStatus={changeProductStatusAction}
          onDeleteProduct={deleteProductAction}
          onSetVariantAxes={setVariantAxesAction}
          onAddVariant={addVariantAction}
          onUpdateVariant={updateVariantAction}
          onDeleteVariant={deleteVariantAction}
          onAddImage={addImageAction}
          onDeleteImage={deleteImageAction}
          onReorderImages={reorderImagesAction}
          onUpdateImage={updateImageAction}
        />
      </PageContainer>
    );
  }

  const effectiveForm =
    result.data.effectiveForm?.status === 'fulfilled'
      ? result.data.effectiveForm.value
      : null;
  const attributeValuesLoaded =
    result.data.attributeValues?.status === 'fulfilled';
  const attributeValues =
    result.data.attributeValues?.status === 'fulfilled'
      ? result.data.attributeValues.value
      : [];
  const relations =
    availability.relations && result.data.relations?.status === 'fulfilled'
      ? (result.data.relations.value ?? undefined)
      : undefined;
  const bundles =
    availability.bundles && result.data.bundles?.status === 'fulfilled'
      ? (result.data.bundles.value ?? undefined)
      : undefined;

  const primaryTranslation =
    product.translations.find((item) => item.locale === locale) ??
    product.translations.find(
      (item) => item.locale === languageSelection?.defaultLocale
    ) ??
    null;

  return (
    <PageContainer
      pageTitle={primaryTranslation?.title || 'Product Editor'}
      pageDescription='RusTok product catalog editor, variant matrix, media gallery, relations, bundles, and effective specifications.'
    >
      {warnings.length > 0 && <p role='alert'>{warnings.join(' ')}</p>}
      <ProductEditorPage
        key={editorKey}
        resourceId={productId}
        writeScope={writeScope}
        languageSelection={languageSelection}
        initialEditorLocale={initialEditorLocale}
        isNew={false}
        initialProduct={product}
        categories={categories}
        brands={availability.brand ? brands : undefined}
        initialEffectiveForm={effectiveForm}
        initialAttributeValues={attributeValues}
        initialAttributeValuesLoaded={attributeValuesLoaded}
        fetchAttributeValues={fetchProductAttributeValuesAction}
        initialRelations={relations}
        initialBundles={bundles}
        onSaveProduct={saveProductAction}
        onChangeStatus={changeProductStatusAction}
        onDeleteProduct={deleteProductAction}
        onAddVariant={addVariantAction}
        onUpdateVariant={updateVariantAction}
        onPreviewVariantAxes={previewVariantAxesAction}
        onSetVariantAxes={setVariantAxesAction}
        onDeleteVariant={deleteVariantAction}
        onAddImage={addImageAction}
        onDeleteImage={deleteImageAction}
        onReorderImages={reorderImagesAction}
        onUpdateImage={updateImageAction}
        onFetchPriceLists={fetchActivePriceListsAction}
        onUpsertVariantPrice={async (_pid, variantId, input) => {
          await upsertVariantPriceAction(variantId, input);
        }}
        onPreviewVariantDiscount={async (variantId, input) => {
          return previewVariantDiscountAction(variantId, input);
        }}
        onApplyVariantDiscount={async (_pid, variantId, input) => {
          await applyVariantDiscountAction(variantId, input);
        }}
        onListMedia={loadMediaLibrary ? handleListMedia : undefined}
        onAddRelation={async (input, idempotencyKey) => {
          await addProductRelationAction(input, idempotencyKey);
        }}
        onRemoveRelation={async (id) => {
          await removeProductRelationAction(id);
        }}
        onReorderRelations={async (pid, type, orderedIds) => {
          await reorderProductRelationsAction(pid, type, orderedIds);
        }}
        onCreateBundle={async (input, idempotencyKey) => {
          await createBundleAction(input, undefined, idempotencyKey);
        }}
        onUpdateBundle={async (bundleId, input) => {
          await updateBundleAction(bundleId, input);
        }}
        onAddBundleItem={async (input, idempotencyKey) => {
          await addBundleItemAction(input, idempotencyKey);
        }}
        onRemoveBundleItem={async (bundleId, itemId) => {
          await removeBundleItemAction(bundleId, itemId);
        }}
        onSearchProducts={async (query) => {
          return searchProductsAction(query);
        }}
        fetchEffectiveForm={fetchEffectiveFormAction}
      />
    </PageContainer>
  );
}
