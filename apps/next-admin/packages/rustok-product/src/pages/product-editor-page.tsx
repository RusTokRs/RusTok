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

import type { CreateVariantInput, UpdateVariantInput } from '../api/products';
import {
  buildProductAttributeValueBatches,
  toProductAttributeValueMap
} from '../attribute-value-state';
import * as React from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import {
  ProductWriteAttempt,
  UNKNOWN_PRODUCT_WRITE,
  type ProductAxesWriteRequest,
  type ProductVariantCreateRequest,
  type ProductVariantUpdateRequest,
  type ProductVariantDeleteRequest,
  type ProductImageAddRequest,
  type ProductImageUpdateRequest,
  type ProductImageDeleteRequest,
  type ProductImageReorderRequest,
  type ProductImageWriteOperation,
  type ProductWriteRequests,
  type ProductWriteHandlers,
  type ProductSavePayload,
  type ProductWriteOutcome,
  type ProductWriteScope
} from '../write-attempt';
import { subscribeProductPeerWrites } from '../peer-write';
import {
  browserProductWriteJournal,
  browserProductVariantWriteJournal,
  PRODUCT_RECOVERY_UNAVAILABLE,
  type ProductJournalRecord,
  type ProductWriteOperation
} from '../write-journal';
import {
  prepareVariantCreateInput,
  variantCreateRefusalKey
} from '../variant-create';
import { useRouter } from 'next/navigation';
import { ProductHeaderBar } from '../components/products/product-header-bar';
import { ProductGeneralCard } from '../components/products/product-general-card';
import { ProductCategoryCard } from '../components/products/product-category-card';
import { ProductVariantsCard } from '../components/products/product-variants-card';
import { ProductChannelPricingCard } from '../components/products/product-channel-pricing-card';
import { InitialVariantsCard } from '../components/products/initial-variants-card';
import {
  emptyInitialVariant,
  normalizeInitialCatalog,
  suggestedInitialAxes,
  orderedInitialAxes,
  type InitialVariantDraft
} from '../variant-draft';
import type { VariantAxisDraftInput } from '../api/types';
import { axesRefusalKey } from '../axis-reconfiguration';
import { ProductVariantAxesCard } from '../components/products/product-variant-axes-card';
import { ProductMediaCard } from '../components/products/product-media-card';
import { ProductRelationsCard } from '@rustok/product-relations-admin/editor';
import { ProductBundleCard } from '@rustok/product-bundles-admin/editor';
import { ProductSeoCard } from '../components/products/product-seo-card';
import { Alert, AlertDescription } from '@/shared/ui/shadcn/alert';
import { AlertCircle, CheckCircle2 } from 'lucide-react';
import type {
  SetVariantAxesInput,
  VariantAxesPreview,
  ProductListItem,
  ProductDetail,
  ProductTranslation,
  ProductVariant,
  ProductImage,
  CatalogCategorySummary,
  ProductBrandItem,
  ActivePriceList,
  PricingAdjustmentPreview,
  UpsertVariantPriceInput,
  VariantDiscountInput,
  ProductEffectiveForm,
  ProductAttributeValuePatch,
  ProductAttributeValueItem
} from '../api/types';
import type { BrandSummary } from '@rustok/brand-admin/api';
import type {
  ProductRelation,
  ProductRelationType,
  AddProductRelationInput
} from '@rustok/product-relations-admin/api';
import type {
  ProductBundle,
  CreateBundleInput,
  UpdateBundleInput,
  AddBundleItemInput
} from '@rustok/product-bundles-admin/api';

type SiteLanguageSelection =
  import('@/shared/api/site-languages-api').SiteLanguageSelection;

export interface ProductEditorPageProps {
  languageSelection: SiteLanguageSelection | null;
  initialEditorLocale: string;
  writeScope: ProductWriteScope;
  resourceId: string;
  recoveryOnly?: boolean;
  /** The Product is gone; only a separately journaled variant attempt can be recovered. */
  variantRecoveryOnly?: boolean;
  initialProduct?: ProductDetail | null;
  categories: CatalogCategorySummary[];
  /** Brand directory for the brand picker; resolved by id against product brands. */
  brands?: BrandSummary[];
  initialEffectiveForm?: ProductEffectiveForm | null;
  initialAttributeValues?: ProductAttributeValueItem[];
  initialAttributeValuesLoaded?: boolean;
  fetchAttributeValues?: (
    productId: string,
    locale: string
  ) => Promise<ProductAttributeValueItem[]>;
  initialRelations?: ProductRelation[];
  isNew?: boolean;
  onSaveProduct: (
    payload: ProductSavePayload,
    idempotencyKey: string
  ) => Promise<ProductWriteOutcome>;
  onChangeStatus?: (
    id: string,
    status: string,
    revision: number | null,
    idempotencyKey: string,
    scope: ProductWriteScope
  ) => Promise<ProductWriteOutcome>;
  onDeleteProduct?: (
    id: string,
    idempotencyKey: string,
    scope: ProductWriteScope
  ) => Promise<ProductWriteOutcome>;
  onAddVariant?: (
    request: ProductVariantCreateRequest,
    idempotencyKey: string
  ) => Promise<ProductWriteOutcome>;
  onUpdateVariant?: (
    request: ProductVariantUpdateRequest,
    idempotencyKey: string
  ) => Promise<ProductWriteOutcome>;
  onDeleteVariant?: (
    request: ProductVariantDeleteRequest,
    idempotencyKey: string
  ) => Promise<ProductWriteOutcome>;
  onFetchPriceLists?: (
    channelId?: string,
    channelSlug?: string
  ) => Promise<ActivePriceList[]>;
  onUpsertVariantPrice?: (
    productId: string,
    variantId: string,
    input: UpsertVariantPriceInput
  ) => Promise<void>;
  onPreviewVariantDiscount?: (
    variantId: string,
    input: VariantDiscountInput
  ) => Promise<PricingAdjustmentPreview>;
  onApplyVariantDiscount?: (
    productId: string,
    variantId: string,
    input: VariantDiscountInput
  ) => Promise<void>;
  onPreviewVariantAxes?: (
    productId: string,
    input: SetVariantAxesInput,
    scope: ProductWriteScope,
    locale: string
  ) => Promise<VariantAxesPreview>;
  onSetVariantAxes?: (
    request: ProductAxesWriteRequest,
    idempotencyKey: string
  ) => Promise<ProductWriteOutcome>;
  onAddImage?: ProductWriteHandlers['image_add'];
  onDeleteImage?: ProductWriteHandlers['image_delete'];
  onReorderImages?: ProductWriteHandlers['image_reorder'];
  onUpdateImage?: ProductWriteHandlers['image_update'];
  onListMedia?: () => Promise<
    Array<{ id: string; name: string; url: string | null }>
  >;
  onAddRelation?: (
    input: AddProductRelationInput,
    idempotencyKey: string
  ) => Promise<void>;
  onRemoveRelation?: (id: string) => Promise<void>;
  onReorderRelations?: (
    productId: string,
    relationType: ProductRelationType,
    orderedIds: string[]
  ) => Promise<void>;
  onSearchProducts?: (query: string) => Promise<ProductListItem[]>;
  onCreateSharedAxisOption?: (
    input: import('../api/types').CreateProductAttributeOptionPayload,
    scope: ProductWriteScope,
    locale: string,
    idempotencyKey: string
  ) => Promise<void>;
  fetchEffectiveForm?: (
    categoryId: string,
    locale: string
  ) => Promise<ProductEffectiveForm | null>;
  initialBundles?: ProductBundle[];
  onCreateBundle?: (
    input: CreateBundleInput,
    idempotencyKey: string
  ) => Promise<void>;
  onUpdateBundle?: (
    bundleId: string,
    input: UpdateBundleInput
  ) => Promise<void>;
  onAddBundleItem?: (
    input: AddBundleItemInput,
    idempotencyKey: string
  ) => Promise<void>;
  onRemoveBundleItem?: (bundleId: string, itemId: string) => Promise<void>;
}

const EMPTY_RELATIONS: ProductRelation[] = [];
const EMPTY_BUNDLES: ProductBundle[] = [];

export function ProductEditorPage({
  languageSelection,
  initialEditorLocale,
  writeScope,
  resourceId,
  recoveryOnly = false,
  variantRecoveryOnly = false,
  initialProduct,
  categories,
  brands,
  initialEffectiveForm = null,
  initialAttributeValues = [],
  initialAttributeValuesLoaded = false,
  initialRelations,
  initialBundles,
  isNew = false,
  onSaveProduct,
  onChangeStatus,
  onDeleteProduct,
  onAddVariant,
  onUpdateVariant,
  onDeleteVariant,
  onFetchPriceLists,
  onUpsertVariantPrice,
  onPreviewVariantDiscount,
  onApplyVariantDiscount,
  onListMedia,
  onPreviewVariantAxes,
  onSetVariantAxes,
  onAddImage,
  onDeleteImage,
  onReorderImages,
  onUpdateImage,
  onAddRelation,
  onRemoveRelation,
  onReorderRelations,
  onSearchProducts,
  fetchEffectiveForm,
  onCreateSharedAxisOption,
  fetchAttributeValues,
  onCreateBundle,
  onUpdateBundle,
  onAddBundleItem,
  onRemoveBundleItem
}: ProductEditorPageProps) {
  const router = useRouter();
  const axesText = useTranslations('product.axes');
  const variantCreateText = useTranslations('product.variantCreate');
  // This predecessor belongs to the local document draft, not to the latest server
  // props. A router refresh must not silently rebase dirty fields onto someone else's
  // revision. Only this editor's confirmed catalog writes advance it; reload to rebase.
  const [documentRevision, setDocumentRevision] = React.useState<number | null>(
    initialProduct?.revision ?? null
  );
  const [requestedLocale, setActiveLocale] = React.useState<string | null>(
    null
  );
  const enabledLanguages = languageSelection?.enabledLanguages ?? [];
  const activeLocale =
    requestedLocale &&
    enabledLanguages.some((entry) => entry.locale === requestedLocale)
      ? requestedLocale
      : initialEditorLocale;
  const [isSaving, setIsSaving] = React.useState(false);
  const peerWriteIdentity = JSON.stringify([
    writeScope.tenantId,
    writeScope.actorId,
    isNew ? null : (initialProduct?.id ?? null)
  ]);
  const [peerWriteConflictIdentity, setPeerWriteConflictIdentity] =
    React.useState<string | null>(null);
  const peerWriteConflict = peerWriteConflictIdentity === peerWriteIdentity;
  React.useEffect(() => {
    if (isNew || recoveryOnly || variantRecoveryOnly || !initialProduct?.id)
      return;
    return subscribeProductPeerWrites(writeScope, initialProduct.id, () =>
      setPeerWriteConflictIdentity(peerWriteIdentity)
    );
  }, [
    isNew,
    recoveryOnly,
    variantRecoveryOnly,
    initialProduct?.id,
    writeScope.tenantId,
    writeScope.actorId,
    peerWriteIdentity
  ]);
  const writeAttempt = React.useRef<ProductWriteAttempt | null>(null);
  const variantWriteAttempt = React.useRef<ProductWriteAttempt | null>(null);
  const [variantRecoveryReady, setVariantRecoveryReady] = React.useState(false);
  const [variantRecoveryError, setVariantRecoveryError] = React.useState<
    string | null
  >(null);
  const [pendingVariantOperation, setPendingVariantOperation] =
    React.useState<Extract<
      ProductWriteOperation,
      'variant_update' | 'variant_delete'
    > | null>(null);
  const [pendingVariantRequest, setPendingVariantRequest] = React.useState<
    ProductVariantUpdateRequest | ProductVariantDeleteRequest | null
  >(null);
  const [recoveryReady, setRecoveryReady] = React.useState(false);
  const [recoveryError, setRecoveryError] = React.useState<string | null>(null);
  const [settledWrite, setSettledWrite] = React.useState<Extract<
    ProductJournalRecord,
    { phase: 'settled' }
  > | null>(null);
  const createdProduct = React.useRef<string | null>(null);
  const deletedProduct = React.useRef(false);
  const [pendingOperation, setPendingOperation] =
    React.useState<ProductWriteOperation | null>(null);
  const [variantCreationDraft, setVariantCreationDraft] = React.useState<{
    input: CreateVariantInput;
    intent: string;
  } | null>(null);
  const [pendingVariantInput, setPendingVariantInput] =
    React.useState<ProductVariantCreateRequest | null>(null);
  const [pendingAxesInput, setPendingAxesInput] =
    React.useState<ProductAxesWriteRequest | null>(null);
  const initializeRecovery = React.useCallback(() => {
    try {
      if (variantRecoveryOnly) {
        setPendingOperation(null);
        setSettledWrite(null);
        setPendingAxesInput(null);
        setPendingVariantInput(null);
        setRecoveryError(null);
        setRecoveryReady(true);
        return;
      }
      if (!writeAttempt.current) {
        writeAttempt.current = new ProductWriteAttempt(
          browserProductWriteJournal(writeScope, resourceId)
        );
      }
      const record = writeAttempt.current.restore();
      if (recoveryOnly && !record)
        throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
      setPendingOperation(writeAttempt.current.pendingOperation);
      setSettledWrite(record?.phase === 'settled' ? record : null);
      setPendingAxesInput(
        record?.phase === 'pending' && record.attempt.operation === 'axes'
          ? record.attempt.request
          : null
      );
      setPendingVariantInput(
        record?.phase === 'pending' && record.attempt.operation === 'variant'
          ? record.attempt.request
          : null
      );
      setRecoveryError(null);
      setRecoveryReady(true);
    } catch {
      setRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setRecoveryReady(false);
    }
  }, [writeScope, resourceId, recoveryOnly, variantRecoveryOnly]);

  const initializeVariantRecovery = React.useCallback(() => {
    try {
      if (isNew) {
        variantWriteAttempt.current = null;
        setPendingVariantOperation(null);
        setPendingVariantRequest(null);
        setVariantRecoveryError(null);
        setVariantRecoveryReady(true);
        return;
      }
      let writer =
        variantWriteAttempt.current ??
        new ProductWriteAttempt(
          browserProductVariantWriteJournal(writeScope, resourceId)
        );
      let record = writer.restore();
      if (variantRecoveryOnly) {
        if (record?.phase !== 'pending') {
          router.replace('/dashboard/product');
          return;
        }
      } else if (record?.phase === 'settled') {
        writer = new ProductWriteAttempt(
          browserProductVariantWriteJournal(writeScope, resourceId, true)
        );
        record = writer.restore();
      }
      variantWriteAttempt.current = writer;
      setPendingVariantOperation(
        record?.phase === 'pending'
          ? (record.attempt.operation as Extract<
              ProductWriteOperation,
              'variant_update' | 'variant_delete'
            >)
          : null
      );
      setPendingVariantRequest(
        record?.phase === 'pending'
          ? (record.attempt.request as
              ProductVariantUpdateRequest | ProductVariantDeleteRequest)
          : null
      );
      setVariantRecoveryError(null);
      setVariantRecoveryReady(true);
    } catch {
      setVariantRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setVariantRecoveryReady(false);
    }
  }, [writeScope, resourceId, isNew, variantRecoveryOnly, router]);

  React.useEffect(() => {
    initializeVariantRecovery();
    const changed = (event: StorageEvent) => {
      if (
        event.key === null ||
        event.key === variantWriteAttempt.current?.storageKey
      ) {
        initializeVariantRecovery();
      }
    };
    window.addEventListener('storage', changed);
    return () => window.removeEventListener('storage', changed);
  }, [initializeVariantRecovery]);

  React.useEffect(() => {
    initializeRecovery();
    const changed = (event: StorageEvent) => {
      if (
        event.key === null ||
        event.key === writeAttempt.current?.storageKey
      ) {
        initializeRecovery();
      }
    };
    window.addEventListener('storage', changed);
    return () => window.removeEventListener('storage', changed);
  }, [initializeRecovery]);

  const [errorMessage, setErrorMessage] = React.useState<string | null>(null);
  const [successMessage, setSuccessMessage] = React.useState<string | null>(
    null
  );

  // General fields
  const [translations, setTranslations] = React.useState<
    Record<string, ProductTranslation>
  >(() => {
    const map: Record<string, ProductTranslation> = {};
    if (initialProduct?.translations) {
      for (const t of initialProduct.translations) {
        map[t.locale] = { ...t };
      }
    }
    return map;
  });

  const [vendor, setVendor] = React.useState(initialProduct?.vendor || '');
  const [sellerId, setSellerId] = React.useState(
    initialProduct?.sellerId || ''
  );
  const [productType, setProductType] = React.useState(
    initialProduct?.productType || 'simple'
  );
  const [shippingProfileSlug, setShippingProfileSlug] = React.useState(
    initialProduct?.shippingProfileSlug || ''
  );
  const [tags, setTags] = React.useState<string[]>(initialProduct?.tags || []);
  const [productBrands, setProductBrands] = React.useState<ProductBrandItem[]>(
    initialProduct?.brands ?? []
  );
  const [status, setStatus] = React.useState(initialProduct?.status || 'DRAFT');

  // Category & Effective Form fields
  const [selectedCategoryId, setSelectedCategoryId] = React.useState(
    initialProduct?.primaryCategoryId || ''
  );
  const [effectiveForm, setEffectiveForm] =
    React.useState<ProductEffectiveForm | null>(initialEffectiveForm);
  const [isLoadingForm, setIsLoadingForm] = React.useState(false);
  const [categoryFormRefresh, setCategoryFormRefresh] = React.useState(0);

  // Localized attribute drafts are independent per locale. Nonlocalized
  // values are shared so switching locale cannot fork a global field.
  const [attributeValuesByLocale, setAttributeValuesByLocale] = React.useState<
    Record<string, Record<string, ProductAttributeValuePatch>>
  >(() =>
    initialAttributeValuesLoaded && initialEditorLocale
      ? {
          [initialEditorLocale]: toProductAttributeValueMap(
            initialAttributeValues
          )
        }
      : {}
  );
  const [loadedAttributeLocales, setLoadedAttributeLocales] = React.useState<
    Set<string>
  >(
    () =>
      new Set(
        initialAttributeValuesLoaded && initialEditorLocale
          ? [initialEditorLocale]
          : []
      )
  );
  const [loadingAttributeLocale, setLoadingAttributeLocale] = React.useState<
    string | null
  >(null);
  const [attributeValuesLoadErrors, setAttributeValuesLoadErrors] =
    React.useState<Record<string, string>>({});
  const [attributeValuesRetryVersion, setAttributeValuesRetryVersion] =
    React.useState(0);
  const [nonLocalizedAttributeValues, setNonLocalizedAttributeValues] =
    React.useState<Record<string, ProductAttributeValuePatch>>({});
  const [
    dirtyLocalizedAttributeIdsByLocale,
    setDirtyLocalizedAttributeIdsByLocale
  ] = React.useState<Record<string, Set<string>>>({});
  const [dirtyNonLocalizedAttributeIds, setDirtyNonLocalizedAttributeIds] =
    React.useState<Set<string>>(new Set());
  const attributeValues = {
    ...(attributeValuesByLocale[activeLocale] ?? {}),
    ...nonLocalizedAttributeValues
  };
  const attributeValuesReady =
    !initialProduct?.id || loadedAttributeLocales.has(activeLocale);
  const isLoadingAttributeValues = loadingAttributeLocale === activeLocale;
  const attributeValuesLoadError =
    attributeValuesLoadErrors[activeLocale] ?? null;

  // Variants & Media State
  const [variants, setVariants] = React.useState<ProductVariant[]>(
    initialProduct?.variants || []
  );
  React.useEffect(() => {
    setVariants(initialProduct?.variants ?? []);
  }, [initialProduct?.id, initialProduct?.variants]);
  const [initialAxes, setInitialAxes] = React.useState<VariantAxisDraftInput[]>(
    []
  );
  const [initialVariants, setInitialVariants] = React.useState<
    InitialVariantDraft[]
  >(() => [emptyInitialVariant()]);
  const initialAxesSeeded = React.useRef(false);
  React.useEffect(() => {
    if (!isNew || !effectiveForm || initialAxesSeeded.current) return;
    initialAxesSeeded.current = true;
    try {
      setInitialAxes(suggestedInitialAxes(effectiveForm));
    } catch (failure) {
      setErrorMessage(
        failure instanceof Error
          ? failure.message
          : 'Review the category axis defaults.'
      );
    }
  }, [isNew, effectiveForm]);
  // Image mutations refresh the owner snapshot. Do not freeze that snapshot
  // in local state: App Router refresh preserves the mounted component.
  const images: ProductImage[] = initialProduct?.images ?? [];

  // Relations State
  const [relations, setRelations] = React.useState<ProductRelation[]>(
    initialRelations || []
  );

  React.useEffect(() => {
    setRelations(initialRelations ?? EMPTY_RELATIONS);
  }, [initialRelations]);

  // Bundles State
  const [bundles, setBundles] = React.useState<ProductBundle[]>(
    initialBundles || []
  );

  React.useEffect(() => {
    setBundles(initialBundles ?? EMPTY_BUNDLES);
  }, [initialBundles]);

  // A form belongs to an exact category/locale selection. Cleanup fences late
  // responses, including when a category is cleared or the editor is unmounted.
  React.useEffect(() => {
    if (!fetchEffectiveForm) return;
    let cancelled = false;
    setEffectiveForm(null);
    if (!selectedCategoryId) {
      setIsLoadingForm(false);
      return;
    }

    setIsLoadingForm(true);
    void fetchEffectiveForm(selectedCategoryId, activeLocale)
      .then((form) => {
        if (!cancelled) setEffectiveForm(form);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setErrorMessage(
            err instanceof Error ? err.message : 'Failed to load category form.'
          );
        }
      })
      .finally(() => {
        if (!cancelled) setIsLoadingForm(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    selectedCategoryId,
    activeLocale,
    fetchEffectiveForm,
    categoryFormRefresh
  ]);

  // Attribute values are fetched for the selected locale independently of the
  // effective form. A late response for a previous locale must never replace
  // the currently selected locale's draft.
  React.useEffect(() => {
    if (!initialProduct?.id) {
      setLoadingAttributeLocale(null);
      return;
    }

    const locale = activeLocale;
    if (loadedAttributeLocales.has(locale)) {
      setLoadingAttributeLocale(null);
      return;
    }

    if (!fetchAttributeValues) {
      setAttributeValuesLoadErrors((prev) => ({
        ...prev,
        [locale]: 'Product attribute values cannot be loaded for this locale.'
      }));
      setLoadingAttributeLocale(null);
      return;
    }

    let cancelled = false;
    setLoadingAttributeLocale(locale);
    setAttributeValuesLoadErrors((prev) => {
      if (!prev[locale]) return prev;
      const next = { ...prev };
      delete next[locale];
      return next;
    });

    void fetchAttributeValues(initialProduct.id, locale)
      .then((values) => {
        if (cancelled) return;
        setAttributeValuesByLocale((prev) => ({
          ...prev,
          [locale]: toProductAttributeValueMap(values)
        }));
        setLoadedAttributeLocales((prev) => {
          const next = new Set(prev);
          next.add(locale);
          return next;
        });
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setAttributeValuesLoadErrors((prev) => ({
            ...prev,
            [locale]:
              error instanceof Error
                ? error.message
                : 'Failed to load product attribute values.'
          }));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingAttributeLocale((current) =>
            current === locale ? null : current
          );
        }
      });

    return () => {
      cancelled = true;
    };
  }, [
    initialProduct?.id,
    activeLocale,
    fetchAttributeValues,
    loadedAttributeLocales,
    attributeValuesRetryVersion
  ]);

  const handleSelectCategory = (categoryId: string) => {
    setSelectedCategoryId(categoryId);
    setEffectiveForm(null);
    setIsLoadingForm(Boolean(categoryId && fetchEffectiveForm));
  };

  const handleTranslationChange = (
    locale: string,
    field: keyof ProductTranslation,
    value: string
  ) => {
    if (!enabledLanguages.some((entry) => entry.locale === locale)) return;
    setTranslations((prev) => {
      const current = prev[locale] || {
        locale,
        title: '',
        handle: '',
        description: '',
        metaTitle: '',
        metaDescription: ''
      };
      return {
        ...prev,
        [locale]: {
          ...current,
          [field]: value
        }
      };
    });
  };

  const handleAttributeValueChange = (
    attributeId: string,
    patch: Partial<ProductAttributeValuePatch>
  ) => {
    const nextValue = {
      ...(attributeValues[attributeId] || { attributeId, kind: 'TEXT' }),
      ...patch
    };
    const definition = effectiveForm?.attributes.find(
      (attribute) => attribute.attributeId === attributeId
    );

    if (definition?.isLocalized) {
      setAttributeValuesByLocale((prev) => ({
        ...prev,
        [activeLocale]: {
          ...(prev[activeLocale] ?? {}),
          [attributeId]: nextValue
        }
      }));
      setDirtyLocalizedAttributeIdsByLocale((prev) => ({
        ...prev,
        [activeLocale]: new Set(prev[activeLocale] ?? []).add(attributeId)
      }));
      return;
    }

    setNonLocalizedAttributeValues((prev) => ({
      ...prev,
      [attributeId]: nextValue
    }));
    setDirtyNonLocalizedAttributeIds((prev) => new Set(prev).add(attributeId));
  };

  const syncVariantRecoveryState = () => {
    const writer = variantWriteAttempt.current;
    const record = writer?.recovery;
    setPendingVariantOperation(
      record?.phase === 'pending'
        ? (record.attempt.operation as Extract<
            ProductWriteOperation,
            'variant_update' | 'variant_delete'
          >)
        : null
    );
    setPendingVariantRequest(
      record?.phase === 'pending'
        ? (record.attempt.request as
            ProductVariantUpdateRequest | ProductVariantDeleteRequest)
        : null
    );
    setVariantRecoveryError(writer?.recoveryError ?? null);
  };

  const syncRecoveryState = () => {
    const writer = writeAttempt.current;
    setPendingOperation(writer?.pendingOperation ?? null);
    const record = writer?.recovery;
    setSettledWrite(record?.phase === 'settled' ? record : null);
    setPendingAxesInput(
      record?.phase === 'pending' && record.attempt.operation === 'axes'
        ? record.attempt.request
        : null
    );
    setPendingVariantInput(
      record?.phase === 'pending' && record.attempt.operation === 'variant'
        ? record.attempt.request
        : null
    );
    setRecoveryError(writer?.recoveryError ?? null);
  };

  const handleResumeVariant = async () => {
    const writer = variantWriteAttempt.current;
    if (!writer || !variantRecoveryReady || writer.isBusy || isSaving) return;
    setErrorMessage(null);
    setIsSaving(true);
    try {
      const unavailable = async (): Promise<ProductWriteOutcome> => ({
        status: 'unknown',
        message: PRODUCT_RECOVERY_UNAVAILABLE
      });
      const result = await writer.resume({
        variant_update: onUpdateVariant ?? unavailable,
        variant_delete: onDeleteVariant ?? unavailable
      });
      if (result?.outcome.status === 'confirmed') {
        // A recovered delete may already be reflected in the Product loaded on this page.
        // If the Variant is still present, this recovery just committed the membership change.
        if (
          !variantRecoveryOnly &&
          result.operation === 'variant_delete' &&
          initialProduct?.variants?.some(
            (variant) => variant.id === result.request.variantId
          )
        ) {
          setDocumentRevision((current) =>
            current === null ? null : current + 1
          );
        }
        if (variantRecoveryOnly) router.push('/dashboard/product');
        else router.refresh();
      } else if (result?.outcome.status === 'rejected') {
        setErrorMessage(result.outcome.message);
        if (variantRecoveryOnly) router.push('/dashboard/product');
      }
    } catch {
      setVariantRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setVariantRecoveryReady(false);
    } finally {
      syncVariantRecoveryState();
      setIsSaving(false);
    }
  };

  // Resume the stored command, not the current form. Recovery also works when
  // the deleted Product can no longer be loaded by the server route.
  const handleResume = async () => {
    const writer = writeAttempt.current;
    if (!writer || !recoveryReady || writer.isBusy || isSaving) return;
    setErrorMessage(null);
    setIsSaving(true);
    try {
      const unavailable = async (): Promise<ProductWriteOutcome> => ({
        status: 'unknown',
        message: PRODUCT_RECOVERY_UNAVAILABLE
      });
      const result = await writer.resume({
        save: onSaveProduct,
        axes: onSetVariantAxes ?? unavailable,
        variant: onAddVariant ?? unavailable,
        status: onChangeStatus
          ? (request, key) =>
              onChangeStatus(
                request.id,
                request.status,
                request.revision,
                key,
                request.scope
              )
          : unavailable,
        delete: onDeleteProduct
          ? (request, key) => onDeleteProduct(request.id, key, request.scope)
          : unavailable,
        image_add: onAddImage ?? unavailable,
        image_update: onUpdateImage ?? unavailable,
        image_delete: onDeleteImage ?? unavailable,
        image_reorder: onReorderImages ?? unavailable
      });
      if (result && result.outcome.status !== 'confirmed') {
        setErrorMessage(
          result.operation === 'axes'
            ? axesText(
                result.outcome.status === 'rejected'
                  ? axesRefusalKey(result.outcome.code)
                  : 'pending'
              )
            : result.operation === 'variant'
              ? variantCreateText(
                  result.outcome.status === 'rejected'
                    ? variantCreateRefusalKey(result.outcome.code)
                    : 'pending'
                )
              : result.outcome.message
        );
      }
      // A recovered acknowledgement deliberately does not rebase current fields.
      // The settled panel opens a fresh owner document (or the catalog).
    } catch {
      setRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setRecoveryReady(false);
    } finally {
      syncRecoveryState();
      setIsSaving(false);
    }
  };

  const handleCorrectDraft = () => {
    const writer = writeAttempt.current;
    if (
      !writer ||
      writer.isBusy ||
      isSaving ||
      recoveryOnly ||
      peerWriteConflict
    )
      return;
    try {
      const record = writer.restore();
      if (record?.phase !== 'settled' || record.outcome.status !== 'rejected')
        return;
      const next = new ProductWriteAttempt(
        browserProductWriteJournal(writeScope, resourceId, true)
      );
      next.restore();
      writeAttempt.current = next;
      if (record.operation === 'variant')
        setVariantCreationDraft({
          input: structuredClone(record.request.input),
          intent: next.storageKey
        });
      setPendingVariantInput(null);
      setSettledWrite(null);
      setPendingOperation(null);
      setRecoveryError(null);
      setRecoveryReady(true);
      setErrorMessage(null);
    } catch {
      setRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setRecoveryReady(false);
    }
  };

  const handleFreshDocument = () => {
    if (!recoveryReady || isSaving || writeAttempt.current?.isBusy) return;
    try {
      const record = writeAttempt.current?.restore();
      if (record?.phase !== 'settled') return;
      if (
        record.operation === 'delete' &&
        record.outcome.status === 'confirmed'
      ) {
        router.push('/dashboard/product');
        return;
      }
      const id =
        record.outcome.status === 'confirmed'
          ? record.outcome.value.id
          : resourceId;
      const url = new URL(
        `/dashboard/product/${encodeURIComponent(id)}`,
        window.location.origin
      );
      // The fresh page initializes and verifies an empty browser baseline before attaching
      // its new marker. A pre-attached random marker without storage would fail closed.
      // Full navigation is intentional: draft state and predecessor are not rebased
      // on new props by a router refresh. The new intent reads a fresh owner document.
      window.location.assign(url);
    } catch {
      setRecoveryError(PRODUCT_RECOVERY_UNAVAILABLE);
      setRecoveryReady(false);
    }
  };

  const handleAddVariant = async (input: CreateVariantInput) => {
    assertEditorialWriteResolved();
    const writer = writeAttempt.current;
    if (!writer || !onAddVariant || isNew || !initialProduct?.id)
      throw new Error(variantCreateText('storage'));
    if (
      variants.length >= 256 ||
      (!initialProduct.variantAxes.length && variants.length > 0)
    )
      throw new Error(variantCreateText('creationUnavailable'));
    const request: ProductVariantCreateRequest = {
      scope: writeScope,
      id: initialProduct.id,
      locale: activeLocale,
      input: prepareVariantCreateInput(input)
    };
    setIsSaving(true);
    setErrorMessage(null);
    try {
      const result = await writer.execute('variant', request, onAddVariant);
      if (!result || result.outcome.status !== 'confirmed') {
        const message = variantCreateText(
          result?.outcome.status === 'rejected'
            ? variantCreateRefusalKey(result.outcome.code)
            : 'pending'
        );
        setErrorMessage(message);
        throw new Error(message);
      }
      // The acknowledgement is an SKU UUID, never a replacement Product predecessor.
      router.refresh();
    } finally {
      syncRecoveryState();
      setIsSaving(false);
    }
  };

  const prepareVariantWriteAttempt = () => {
    let writer = variantWriteAttempt.current;
    if (!writer || !variantRecoveryReady || variantRecoveryError)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const record = writer.restore();
    if (record?.phase === 'pending') throw new Error(UNKNOWN_PRODUCT_WRITE);
    if (record?.phase === 'settled') {
      writer = new ProductWriteAttempt(
        browserProductVariantWriteJournal(writeScope, resourceId, true)
      );
      writer.restore();
      variantWriteAttempt.current = writer;
    }
    return writer;
  };

  const handleUpdateVariant = async (
    variantId: string,
    input: UpdateVariantInput
  ) => {
    assertEditorialWriteResolved();
    if (!initialProduct?.id || !onUpdateVariant || isNew)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const writer = prepareVariantWriteAttempt();
    const request: ProductVariantUpdateRequest = {
      id: initialProduct.id,
      variantId,
      scope: writeScope,
      input: structuredClone(input)
    };
    setIsSaving(true);
    setErrorMessage(null);
    try {
      const result = await writer.execute(
        'variant_update',
        request,
        onUpdateVariant
      );
      const outcome = result?.outcome;
      if (outcome?.status !== 'confirmed') {
        const message = outcome?.message ?? PRODUCT_RECOVERY_UNAVAILABLE;
        setErrorMessage(message);
        throw new Error(message);
      }
      router.refresh();
    } finally {
      syncVariantRecoveryState();
      setIsSaving(false);
    }
  };

  const handleDeleteVariant = async (
    variantId: string,
    expectedRevision: string
  ) => {
    assertEditorialWriteResolved();
    if (!initialProduct?.id || !onDeleteVariant || isNew)
      throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    const writer = prepareVariantWriteAttempt();
    const request: ProductVariantDeleteRequest = {
      id: initialProduct.id,
      variantId,
      expectedRevision,
      scope: writeScope
    };
    setIsSaving(true);
    setErrorMessage(null);
    try {
      const result = await writer.execute(
        'variant_delete',
        request,
        onDeleteVariant
      );
      const outcome = result?.outcome;
      if (outcome?.status !== 'confirmed') {
        const message = outcome?.message ?? PRODUCT_RECOVERY_UNAVAILABLE;
        setErrorMessage(message);
        throw new Error(message);
      }
      // Variant membership advances the owning Product revision exactly once. Only a
      // confirmed receipt advances this local predecessor; concurrent external writes
      // still leave it stale and are rejected by the Product owner on the next save.
      setDocumentRevision((current) => (current === null ? null : current + 1));
      router.refresh();
    } finally {
      syncVariantRecoveryState();
      setIsSaving(false);
    }
  };

  // Main Save Handler
  const handleSave = async () => {
    if (
      peerWriteConflict ||
      !recoveryReady ||
      !variantRecoveryReady ||
      !!variantRecoveryError ||
      pendingVariantOperation !== null ||
      !writeAttempt.current ||
      (isLoadingForm && !writeAttempt.current.pendingOperation) ||
      ((isLoadingAttributeValues || !attributeValuesReady) &&
        !writeAttempt.current.pendingOperation) ||
      isSaving ||
      writeAttempt.current.isBusy
    )
      return;
    if (createdProduct.current) {
      router.push(`/dashboard/product/${createdProduct.current}`);
      return;
    }
    if (deletedProduct.current) return;
    if (writeAttempt.current.pendingOperation) {
      await handleResume();
      return;
    }
    if (writeAttempt.current.recovery?.phase === 'settled') return;
    if (selectedCategoryId && !effectiveForm) {
      setErrorMessage('Load the selected category form before saving.');
      return;
    }
    setErrorMessage(null);
    setSuccessMessage(null);

    const primaryTitle =
      translations[activeLocale]?.title?.trim() ||
      translations.en?.title?.trim();
    if (!primaryTitle) {
      setErrorMessage('Product title is required.');
      return;
    }

    let normalizedVariants: InitialVariantDraft[] | undefined;
    if (isNew) {
      try {
        if (selectedCategoryId && !effectiveForm)
          throw new Error('Load the selected category form before saving.');
        normalizedVariants = normalizeInitialCatalog(
          initialAxes,
          initialVariants,
          effectiveForm
        );
      } catch (failure) {
        setErrorMessage(
          failure instanceof Error
            ? failure.message
            : 'Initial variants are invalid.'
        );
        return;
      }
    }

    setIsSaving(true);
    try {
      const translationList = Object.values(translations).filter(
        (t) => t.title.trim().length > 0
      );

      // Preserve every edited locale and emit shared fields only once.
      const writableAttributeIds = new Set(
        (effectiveForm?.attributes ?? [])
          .filter(
            (attribute) =>
              !attribute.isDisabled && attribute.scope !== 'variant'
          )
          .map((attribute) => attribute.attributeId)
      );
      const attributeValueBatches = buildProductAttributeValueBatches(
        {
          activeLocale,
          valuesByLocale: attributeValuesByLocale,
          nonLocalizedValues: nonLocalizedAttributeValues,
          dirtyLocalizedAttributeIdsByLocale,
          dirtyNonLocalizedAttributeIds
        },
        writableAttributeIds
      );

      const attempt = await writeAttempt.current.execute(
        'save',
        {
          scope: writeScope,
          id: initialProduct?.id,
          isNew,
          translations: translationList,
          vendor: vendor.trim() || undefined,
          sellerId: sellerId.trim() || undefined,
          productType,
          shippingProfileSlug: shippingProfileSlug.trim() || undefined,
          primaryCategoryId: selectedCategoryId || null,
          tags,
          ...(!isNew &&
            brands !== undefined && {
              brands: productBrands.map(
                ({ brandId, isPrimary, role, position }) => ({
                  brandId,
                  isPrimary,
                  role,
                  position
                })
              )
            }),
          status,
          revision: documentRevision,
          ...(isNew
            ? { variantAxes: initialAxes, initialVariants: normalizedVariants }
            : {}),
          attributeValueBatches,
          activeLocale
        },
        onSaveProduct
      );
      if (!attempt) return;
      if (attempt.outcome.status !== 'confirmed') {
        setErrorMessage(attempt.outcome.message);
        return;
      }
      const res = attempt.outcome.value;

      if (typeof res.revision === 'number') {
        setDocumentRevision(res.revision);
      }

      setDirtyLocalizedAttributeIdsByLocale({});
      setDirtyNonLocalizedAttributeIds(new Set());
      setSuccessMessage(
        isNew ? 'Product created successfully!' : 'Changes saved successfully.'
      );

      if (isNew && res.id) {
        createdProduct.current = res.id;
        router.push(`/dashboard/product/${res.id}`);
      }
    } catch (err: unknown) {
      const msg =
        err instanceof Error ? err.message : 'Failed to save product.';
      if (!msg.includes('NEXT_REDIRECT')) {
        setErrorMessage(msg);
      }
    } finally {
      syncRecoveryState();
      setIsSaving(false);
    }
  };

  const handleStatusChange = async (newStatus: string) => {
    if (
      peerWriteConflict ||
      !recoveryReady ||
      !variantRecoveryReady ||
      !!variantRecoveryError ||
      pendingVariantOperation !== null ||
      !writeAttempt.current ||
      isSaving ||
      writeAttempt.current.isBusy ||
      deletedProduct.current ||
      isNew ||
      !initialProduct?.id ||
      !onChangeStatus
    )
      return;
    setErrorMessage(null);
    setSuccessMessage(null);
    setIsSaving(true);
    try {
      const attempt = await writeAttempt.current.execute(
        'status',
        {
          id: initialProduct.id,
          status: newStatus,
          revision: documentRevision,
          scope: writeScope
        },
        (request, key) =>
          onChangeStatus(
            request.id,
            request.status,
            request.revision,
            key,
            request.scope
          )
      );
      if (!attempt) return;
      if (attempt.outcome.status !== 'confirmed') {
        setErrorMessage(attempt.outcome.message);
        return;
      }
      const result = attempt.outcome.value;
      if (typeof result.revision === 'number')
        setDocumentRevision(result.revision);
      setStatus(attempt.request.status);
      setSuccessMessage(`Product status updated to ${attempt.request.status}.`);
    } finally {
      syncRecoveryState();
      setIsSaving(false);
    }
  };

  const handleDelete = async () => {
    if (
      peerWriteConflict ||
      !recoveryReady ||
      !variantRecoveryReady ||
      !!variantRecoveryError ||
      pendingVariantOperation !== null ||
      !writeAttempt.current ||
      isSaving ||
      writeAttempt.current.isBusy ||
      !initialProduct?.id ||
      !onDeleteProduct
    )
      return;
    if (deletedProduct.current) {
      router.push('/dashboard/product');
      return;
    }
    if (confirm('Are you sure you want to permanently delete this product?')) {
      setIsSaving(true);
      try {
        const attempt = await writeAttempt.current.execute(
          'delete',
          { id: initialProduct.id, scope: writeScope },
          (request, key) => onDeleteProduct(request.id, key, request.scope)
        );
        if (!attempt) return;
        if (attempt.outcome.status !== 'confirmed') {
          setErrorMessage(attempt.outcome.message);
          return;
        }
        deletedProduct.current = true;
        router.push('/dashboard/product');
      } finally {
        syncRecoveryState();
        setIsSaving(false);
      }
    }
  };

  const assertEditorialWriteResolved = () => {
    // Portal dialogs are outside the disabled fieldset. Guard the callbacks too,
    // including stale closures opened before the editorial request began.
    const writer = writeAttempt.current;
    writer?.restore();
    const variantWriter = variantWriteAttempt.current;
    variantWriter?.restore();
    if (
      peerWriteConflict ||
      !recoveryReady ||
      !variantRecoveryReady ||
      !!variantRecoveryError ||
      !writer ||
      writer.pendingOperation ||
      writer.isBusy ||
      writer.recoveryError ||
      writer.recovery?.phase === 'settled' ||
      variantWriter?.pendingOperation ||
      variantWriter?.isBusy ||
      variantWriter?.recoveryError ||
      deletedProduct.current
    ) {
      throw new Error(
        'Resolve the previous Product operation before making other changes.'
      );
    }
  };

  const executeImageWrite = async <K extends ProductImageWriteOperation>(
    operation: K,
    request: ProductWriteRequests[K],
    send: ProductWriteHandlers[K]
  ) => {
    assertEditorialWriteResolved();
    const writer = writeAttempt.current;
    if (!writer) throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
    setIsSaving(true);
    setErrorMessage(null);
    try {
      const result = await writer.execute(operation, request, send);
      if (!result || result.outcome.status !== 'confirmed') {
        const message =
          result?.outcome.status === 'rejected'
            ? result.outcome.message
            : UNKNOWN_PRODUCT_WRITE;
        setErrorMessage(message);
        throw new Error(message);
      }
      router.refresh();
    } finally {
      syncRecoveryState();
      setIsSaving(false);
    }
  };

  return (
    <div className='animate-in fade-in mx-auto flex max-w-6xl flex-col gap-6 pb-16 duration-150'>
      {recoveryError && (
        <Alert variant='destructive'>
          <AlertDescription>
            {recoveryError}
            <button
              type='button'
              className='ml-3 underline'
              disabled={isSaving}
              onClick={initializeRecovery}
            >
              Retry recovery
            </button>
          </AlertDescription>
        </Alert>
      )}
      {variantRecoveryError && (
        <Alert variant='destructive'>
          <AlertDescription>
            {variantRecoveryError}
            <button
              type='button'
              className='ml-3 underline'
              disabled={isSaving}
              onClick={initializeVariantRecovery}
            >
              Retry variant recovery
            </button>
          </AlertDescription>
        </Alert>
      )}
      {pendingVariantOperation && (
        <Alert>
          <AlertDescription>
            The previous variant{' '}
            {pendingVariantOperation === 'variant_update'
              ? 'update'
              : 'deletion'}{' '}
            has an unconfirmed outcome. Its exact request and idempotency key
            are saved in this browser.
            {pendingVariantRequest ? (
              <details className='mt-2 text-xs'>
                <summary>Saved variant request</summary>
                <pre className='max-h-64 overflow-auto whitespace-pre-wrap'>
                  {JSON.stringify(pendingVariantRequest, null, 2)}
                </pre>
              </details>
            ) : null}
            <button
              type='button'
              className='ml-3 underline'
              disabled={isSaving || !variantRecoveryReady}
              onClick={handleResumeVariant}
            >
              Retry exact variant operation
            </button>
          </AlertDescription>
        </Alert>
      )}
      {pendingOperation && (
        <Alert>
          <AlertDescription>
            {pendingOperation === 'axes' ? (
              axesText('pending')
            ) : pendingOperation === 'variant' ? (
              variantCreateText('pending')
            ) : (
              <>
                The previous {pendingOperation} has an unconfirmed outcome. Its
                original request and key are saved in this browser. Do not start
                a different operation.
              </>
            )}
            {pendingVariantInput ? (
              <details className='mt-2 text-xs'>
                <summary>{variantCreateText('savedRequest')}</summary>
                <pre className='max-h-64 overflow-auto whitespace-pre-wrap'>
                  {JSON.stringify(pendingVariantInput, null, 2)}
                </pre>
              </details>
            ) : null}
            {pendingAxesInput ? (
              <details className='mt-2 text-xs'>
                <summary>{axesText('savedRequest')}</summary>
                <pre className='max-h-64 overflow-auto whitespace-pre-wrap'>
                  {JSON.stringify(pendingAxesInput, null, 2)}
                </pre>
              </details>
            ) : null}
            <button
              type='button'
              className='ml-3 underline'
              disabled={isSaving || !recoveryReady}
              onClick={handleResume}
            >
              {pendingOperation === 'axes'
                ? axesText('retry')
                : pendingOperation === 'variant'
                  ? variantCreateText('retry')
                  : 'Retry previous operation'}
            </button>
          </AlertDescription>
        </Alert>
      )}
      {settledWrite && (
        <Alert>
          <AlertDescription>
            {settledWrite.outcome.status === 'rejected'
              ? settledWrite.operation === 'axes'
                ? axesText(axesRefusalKey(settledWrite.outcome.code))
                : settledWrite.operation === 'variant'
                  ? variantCreateText(
                      variantCreateRefusalKey(settledWrite.outcome.code)
                    )
                  : settledWrite.outcome.message
              : settledWrite.operation === 'axes'
                ? axesText('saved')
                : settledWrite.operation === 'variant'
                  ? variantCreateText('confirmed')
                  : `The previous ${settledWrite.operation} is confirmed. This editor intent is complete.`}
            {settledWrite.operation === 'variant' &&
            settledWrite.outcome.status === 'confirmed' ? (
              <code className='ml-2'>
                {settledWrite.outcome.value.variantId}
              </code>
            ) : null}
            {settledWrite.operation === 'variant' ? (
              <details className='mt-2 text-xs'>
                <summary>{variantCreateText('savedRequest')}</summary>
                <pre className='max-h-64 overflow-auto whitespace-pre-wrap'>
                  {JSON.stringify(settledWrite.request, null, 2)}
                </pre>
              </details>
            ) : null}
            {settledWrite.operation === 'variant'
              ? variantCreateText('freshWarning')
              : 'Opening a fresh editor discards local unsaved fields.'}
            <button
              type='button'
              className='ml-3 underline'
              disabled={isSaving || !recoveryReady || peerWriteConflict}
              onClick={handleFreshDocument}
            >
              {settledWrite.operation === 'delete' &&
              settledWrite.outcome.status === 'confirmed'
                ? 'Open catalog'
                : settledWrite.operation === 'variant'
                  ? variantCreateText('fresh')
                  : 'Open fresh editor'}
            </button>
            {!recoveryOnly && settledWrite.outcome.status === 'rejected' && (
              <button
                type='button'
                className='ml-3 underline'
                disabled={isSaving || !recoveryReady || peerWriteConflict}
                onClick={handleCorrectDraft}
              >
                {settledWrite.operation === 'variant'
                  ? variantCreateText('correct')
                  : 'Correct this draft as a new operation'}
              </button>
            )}
          </AlertDescription>
        </Alert>
      )}
      {/* Alerts */}
      {peerWriteConflict && (
        <Alert variant='destructive' role='alert'>
          <AlertDescription>
            This Product changed in another tab or client. New writes are
            blocked; reload the Product to review the current revision.
            <button
              type='button'
              className='ml-3 underline'
              onClick={() => window.location.reload()}
            >
              Reload Product
            </button>
          </AlertDescription>
        </Alert>
      )}
      {errorMessage && (
        <Alert variant='destructive' className='rounded-2xl'>
          <AlertCircle className='h-4 w-4' />
          <AlertDescription className='text-xs'>
            {errorMessage}
          </AlertDescription>
        </Alert>
      )}
      {successMessage && (
        <Alert className='rounded-2xl border-emerald-500/30 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'>
          <CheckCircle2 className='h-4 w-4' />
          <AlertDescription className='text-xs'>
            {successMessage}
          </AlertDescription>
        </Alert>
      )}

      {recoveryOnly && (
        <p>
          The Product could not be loaded. Only recovery of its saved operation
          is available.{' '}
          <a className='underline' href='/dashboard/product'>
            Open catalog
          </a>
        </p>
      )}
      {!recoveryOnly && (
        <>
          {/* Top Header Bar with Save & Lifecycle */}
          <ProductHeaderBar
            title={translations[activeLocale]?.title || ''}
            status={status}
            isNew={isNew}
            isSaving={isSaving}
            disabled={
              peerWriteConflict ||
              !recoveryReady ||
              !!recoveryError ||
              !variantRecoveryReady ||
              !!variantRecoveryError ||
              !!pendingOperation ||
              pendingVariantOperation !== null ||
              !!settledWrite ||
              isLoadingAttributeValues ||
              !attributeValuesReady
            }
            onSave={handleSave}
            onStatusChange={
              onChangeStatus && !pendingOperation
                ? handleStatusChange
                : undefined
            }
            onDelete={!pendingOperation ? handleDelete : undefined}
          />

          {attributeValuesLoadError && (
            <Alert className='border-destructive/40'>
              <AlertCircle className='h-4 w-4' />
              <AlertDescription className='flex items-center justify-between gap-3'>
                <span>{attributeValuesLoadError}</span>
                <button
                  type='button'
                  className='shrink-0 text-sm underline'
                  onClick={() =>
                    setAttributeValuesRetryVersion((version) => version + 1)
                  }
                >
                  Retry
                </button>
              </AlertDescription>
            </Alert>
          )}

          <fieldset
            disabled={
              isSaving ||
              peerWriteConflict ||
              !recoveryReady ||
              !!recoveryError ||
              !variantRecoveryReady ||
              !!variantRecoveryError ||
              !!pendingOperation ||
              pendingVariantOperation !== null ||
              !!settledWrite
            }
            className='contents'
          >
            {/* Two Column Layout */}
            <div className='grid grid-cols-1 items-start gap-6 lg:grid-cols-3'>
              {/* Left (Main) Column - 2 Cols */}
              <div className='space-y-6 lg:col-span-2'>
                {/* General Information */}
                <ProductGeneralCard
                  translations={translations}
                  activeLocale={activeLocale}
                  onActiveLocaleChange={setActiveLocale}
                  enabledLanguages={enabledLanguages}
                  onTranslationChange={handleTranslationChange}
                  vendor={vendor}
                  onVendorChange={setVendor}
                  sellerId={sellerId}
                  onSellerIdChange={setSellerId}
                  productType={productType}
                  onProductTypeChange={setProductType}
                  shippingProfileSlug={shippingProfileSlug}
                  onShippingProfileSlugChange={setShippingProfileSlug}
                  tags={tags}
                  onTagsChange={setTags}
                  brands={brands}
                  productBrands={productBrands}
                  onProductBrandsChange={
                    brands === undefined ? undefined : setProductBrands
                  }
                  canManageBrands={!isNew && !recoveryOnly}
                  disabled={isSaving || pendingOperation !== null}
                />

                {/* Category & Effective Attributes Form */}
                <ProductCategoryCard
                  categories={categories}
                  selectedCategoryId={selectedCategoryId}
                  onSelectCategory={handleSelectCategory}
                  effectiveForm={effectiveForm}
                  isLoadingForm={isLoadingForm || isLoadingAttributeValues}
                  attributeValues={attributeValues}
                  onAttributeValueChange={handleAttributeValueChange}
                  disabled={
                    isSaving ||
                    pendingOperation !== null ||
                    isLoadingAttributeValues ||
                    !attributeValuesReady
                  }
                />

                {initialProduct &&
                selectedCategoryId !==
                  (initialProduct.primaryCategoryId ?? '') ? (
                  <p role='status' className='text-muted-foreground text-sm'>
                    The category has unsaved changes. Save or discard the
                    category change before editing persisted axes.
                  </p>
                ) : null}
                {/* Variant axes (ADR identity model) */}
                {initialProduct?.id ? (
                  <ProductVariantAxesCard
                    productId={initialProduct.id}
                    locale={activeLocale}
                    axes={initialProduct.variantAxes ?? []}
                    effectiveForm={
                      selectedCategoryId ===
                      (initialProduct.primaryCategoryId ?? '')
                        ? effectiveForm
                        : initialEffectiveForm
                    }
                    disabled={
                      isSaving ||
                      !recoveryReady ||
                      !!recoveryError ||
                      !!settledWrite ||
                      pendingOperation !== null ||
                      selectedCategoryId !==
                        (initialProduct.primaryCategoryId ?? '')
                    }
                    onPreviewAxes={
                      onPreviewVariantAxes
                        ? async (input) => {
                            assertEditorialWriteResolved();
                            return onPreviewVariantAxes(
                              initialProduct.id,
                              input,
                              writeScope,
                              activeLocale
                            );
                          }
                        : undefined
                    }
                    onSaveAxes={
                      onSetVariantAxes
                        ? async (input) => {
                            assertEditorialWriteResolved();
                            const writer = writeAttempt.current;
                            if (!writer)
                              throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
                            setIsSaving(true);
                            setErrorMessage(null);
                            try {
                              const attempt = await writer.execute(
                                'axes',
                                {
                                  id: initialProduct.id,
                                  scope: writeScope,
                                  locale: activeLocale,
                                  input
                                },
                                onSetVariantAxes
                              );
                              if (!attempt)
                                throw new Error(PRODUCT_RECOVERY_UNAVAILABLE);
                              if (attempt.outcome.status !== 'confirmed') {
                                const message = axesText(
                                  attempt.outcome.status === 'rejected'
                                    ? axesRefusalKey(attempt.outcome.code)
                                    : 'pending'
                                );
                                setErrorMessage(message);
                                throw new Error(message);
                              }
                              // The canonical receipt returns axes, not a Product revision. Do not
                              // invent a predecessor or silently rebase a dirty document. The settled
                              // recovery panel opens a fresh owner document on an explicit action.
                            } finally {
                              syncRecoveryState();
                              setIsSaving(false);
                            }
                          }
                        : undefined
                    }
                  />
                ) : null}

                {/* Pricing & Variants Matrix */}
                {isNew ? (
                  <InitialVariantsCard
                    form={effectiveForm}
                    dictionaryScope={JSON.stringify([
                      writeScope.tenantId,
                      writeScope.actorId,
                      activeLocale,
                      selectedCategoryId
                    ])}
                    onCreateSharedOption={
                      onCreateSharedAxisOption &&
                      activeLocale &&
                      selectedCategoryId
                        ? async (input, attemptKey) => {
                            await onCreateSharedAxisOption(
                              input,
                              writeScope,
                              activeLocale,
                              attemptKey
                            );
                            // Refresh only schema metadata, not the Product or selected SKU draft.
                            setCategoryFormRefresh((revision) => revision + 1);
                          }
                        : undefined
                    }
                    axes={initialAxes}
                    variants={initialVariants}
                    onAxesChange={(axes) => {
                      initialAxesSeeded.current = true;
                      setInitialAxes(orderedInitialAxes(axes));
                    }}
                    onVariantsChange={(rows) => {
                      initialAxesSeeded.current = true;
                      setInitialVariants(rows);
                    }}
                    disabled={
                      isSaving || pendingOperation !== null || isLoadingForm
                    }
                  />
                ) : (
                  <ProductVariantsCard
                    variants={variants}
                    images={images}
                    axes={initialProduct?.variantAxes ?? []}
                    creationDraft={variantCreationDraft}
                    onAddVariant={
                      initialProduct?.id && onAddVariant
                        ? handleAddVariant
                        : undefined
                    }
                    onUpdateVariant={
                      onUpdateVariant ? handleUpdateVariant : undefined
                    }
                    onDeleteVariant={
                      onDeleteVariant ? handleDeleteVariant : undefined
                    }
                    disabled={
                      !recoveryReady ||
                      !!recoveryError ||
                      !variantRecoveryReady ||
                      !!variantRecoveryError ||
                      isSaving ||
                      pendingOperation !== null ||
                      pendingVariantOperation !== null ||
                      settledWrite !== null
                    }
                  />
                )}

                {/* Channel Pricing (price lists & discounts via the Pricing owner) */}
                {!isNew && initialProduct?.id && (
                  <ProductChannelPricingCard
                    variants={variants}
                    onFetchPriceLists={onFetchPriceLists}
                    onUpsertPrice={
                      onUpsertVariantPrice
                        ? async (variantId, input) => {
                            assertEditorialWriteResolved();
                            await onUpsertVariantPrice(
                              initialProduct.id,
                              variantId,
                              input
                            );
                            router.refresh();
                          }
                        : undefined
                    }
                    onPreviewDiscount={onPreviewVariantDiscount}
                    onApplyDiscount={
                      onApplyVariantDiscount
                        ? async (variantId, input) => {
                            assertEditorialWriteResolved();
                            await onApplyVariantDiscount(
                              initialProduct.id,
                              variantId,
                              input
                            );
                            router.refresh();
                          }
                        : undefined
                    }
                    disabled={
                      !recoveryReady ||
                      !!recoveryError ||
                      isSaving ||
                      pendingOperation !== null
                    }
                  />
                )}

                {/* Product Relations (Cross-sell, Up-sell, Accessories, Alternatives) */}
                {!isNew &&
                  initialProduct?.id &&
                  initialRelations !== undefined && (
                    <ProductRelationsCard
                      productId={initialProduct.id}
                      relations={relations}
                      onAddRelation={
                        onAddRelation
                          ? async (input, idempotencyKey) => {
                              assertEditorialWriteResolved();
                              await onAddRelation(input, idempotencyKey);
                              router.refresh();
                            }
                          : undefined
                      }
                      onRemoveRelation={
                        onRemoveRelation
                          ? async (id) => {
                              assertEditorialWriteResolved();
                              await onRemoveRelation(id);
                              setRelations((prev) =>
                                prev.filter((r) => r.id !== id)
                              );
                              router.refresh();
                            }
                          : undefined
                      }
                      onReorderRelations={
                        onReorderRelations
                          ? async (pId, type, orderedIds) => {
                              assertEditorialWriteResolved();
                              await onReorderRelations(pId, type, orderedIds);
                              router.refresh();
                            }
                          : undefined
                      }
                      onSearchProducts={onSearchProducts}
                      disabled={isSaving || pendingOperation !== null}
                    />
                  )}

                {/* Product Bundle & Kit Composition */}
                {!isNew &&
                  initialProduct?.id &&
                  initialBundles !== undefined && (
                    <ProductBundleCard
                      productId={initialProduct.id}
                      productTitle={translations[activeLocale]?.title || ''}
                      productHandle={translations[activeLocale]?.handle || ''}
                      bundle={
                        bundles.find(
                          (b) => b.bundleProductId === initialProduct.id
                        ) ||
                        bundles[0] ||
                        null
                      }
                      onCreateBundle={
                        onCreateBundle
                          ? async (input, idempotencyKey) => {
                              assertEditorialWriteResolved();
                              await onCreateBundle(input, idempotencyKey);
                              router.refresh();
                            }
                          : undefined
                      }
                      onUpdateBundle={
                        onUpdateBundle
                          ? async (bundleId, input) => {
                              assertEditorialWriteResolved();
                              await onUpdateBundle(bundleId, input);
                              router.refresh();
                            }
                          : undefined
                      }
                      onAddBundleItem={
                        onAddBundleItem
                          ? async (input, idempotencyKey) => {
                              assertEditorialWriteResolved();
                              await onAddBundleItem(input, idempotencyKey);
                              router.refresh();
                            }
                          : undefined
                      }
                      onRemoveBundleItem={
                        onRemoveBundleItem
                          ? async (bundleId, itemId) => {
                              assertEditorialWriteResolved();
                              await onRemoveBundleItem(bundleId, itemId);
                              router.refresh();
                            }
                          : undefined
                      }
                      onSearchProducts={
                        onSearchProducts
                          ? async (q) => {
                              const items = await onSearchProducts(q);
                              return items.map((p) => ({
                                id: p.id,
                                title: p.title,
                                handle: p.handle,
                                sku: undefined,
                                thumbnail: undefined,
                                price: undefined
                              }));
                            }
                          : undefined
                      }
                      disabled={isSaving || pendingOperation !== null}
                    />
                  )}
              </div>

              {/* Right (Sidebar) Column - 1 Col */}
              <div className='space-y-6'>
                {/* Media Gallery */}
                <ProductMediaCard
                  images={images}
                  activeLocale={activeLocale}
                  onAddImage={
                    initialProduct?.id && onAddImage
                      ? (img) =>
                          executeImageWrite(
                            'image_add',
                            {
                              id: initialProduct.id,
                              scope: writeScope,
                              input: { ...img, locale: activeLocale }
                            } satisfies ProductImageAddRequest,
                            onAddImage
                          )
                      : undefined
                  }
                  onDeleteImage={
                    initialProduct?.id && onDeleteImage
                      ? (imageId) =>
                          executeImageWrite(
                            'image_delete',
                            {
                              id: initialProduct.id,
                              imageId,
                              scope: writeScope
                            } satisfies ProductImageDeleteRequest,
                            onDeleteImage
                          )
                      : undefined
                  }
                  onReorderImages={
                    initialProduct?.id && onReorderImages
                      ? (imageIds) =>
                          executeImageWrite(
                            'image_reorder',
                            {
                              id: initialProduct.id,
                              imageIds,
                              scope: writeScope
                            } satisfies ProductImageReorderRequest,
                            onReorderImages
                          )
                      : undefined
                  }
                  onUpdateImage={
                    initialProduct?.id && onUpdateImage
                      ? (imageId, input) =>
                          executeImageWrite(
                            'image_update',
                            {
                              id: initialProduct.id,
                              imageId,
                              scope: writeScope,
                              input
                            } satisfies ProductImageUpdateRequest,
                            onUpdateImage
                          )
                      : undefined
                  }
                  onListMedia={onListMedia}
                  disabled={
                    isSaving ||
                    pendingOperation !== null ||
                    settledWrite !== null ||
                    pendingVariantOperation !== null
                  }
                />

                {/* SEO Card */}
                <ProductSeoCard
                  translation={
                    translations[activeLocale] || {
                      locale: activeLocale,
                      title: '',
                      handle: '',
                      description: '',
                      metaTitle: '',
                      metaDescription: ''
                    }
                  }
                  activeLocale={activeLocale}
                  onChange={(field, val) =>
                    handleTranslationChange(activeLocale, field, val)
                  }
                  disabled={isSaving || pendingOperation !== null}
                />
              </div>
            </div>
          </fieldset>
        </>
      )}
    </div>
  );
}
