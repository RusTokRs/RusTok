/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

/** Structural projection of the host executor; resolution/auth remain host-owned. */
export interface GqlOpts {
  locale?: string;
  expectedSessionId?: string | null;
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  graphql?: <TVariables, TData>(
    query: string,
    variables: TVariables,
    token?: string | null,
    tenantSlug?: string | null,
    options?: {
      expectedSessionId?: string | null;
      tenantId?: string | null;
      locale?: string;
      graphqlUrl?: string;
    }
  ) => Promise<TData>;
}

export type CreateVariantInput = {
  axisValues?: VariantAxisValueInput[];
  sku?: string | null;
  barcode?: string | null;
  shippingProfileSlug?: string | null;
  prices: Array<{
    currencyCode: string;
    amount: string;
    compareAtAmount?: string | null;
  }>;
  inventoryQuantity?: number;
  inventoryPolicy?: string;
};

export interface CatalogCategorySummary {
  id: string;
  parentId: string | null;
  code: string;
  slug: string;
  path: string;
  kind: string;
  name: string;
}

export interface ProductCatalogSearchOption {
  value: string;
  label: string;
}

export interface ProductCatalogFacetValue {
  value: string;
  label: string;
  count: number;
}

export interface ProductCatalogFacet {
  code: string;
  label: string;
  valueType: string;
  isLocalized: boolean;
  isEnumerable: boolean;
  isTruncated: boolean;
  totalProducts: number;
  values: ProductCatalogFacetValue[];
}

export interface CreateCatalogCategoryPayload {
  parentId?: string | null;
  code: string;
  slug: string;
  kind?: string;
  ruleJson?: string;
  name: string;
  description?: string;
}

export interface ProductAttributeSummary {
  id: string;
  code: string;
  valueType: string;
  scope: 'product' | 'variant' | 'both';
  isLocalized: boolean;
  isFilterable: boolean;
  isSearchable: boolean;
  isSortable: boolean;
  showOnStorefront: boolean;
  label: string;
}

export interface CreateProductAttributePayload {
  code: string;
  valueType: string;
  scope: 'product' | 'variant' | 'both';
  label: string;
  helpText?: string;
  isLocalized: boolean;
  isFilterable: boolean;
  isSearchable: boolean;
  isSortable: boolean;
  showOnStorefront: boolean;
}

export interface CreateProductAttributeOptionPayload {
  attributeId: string;
  code: string;
  label: string;
  position: number;
}

export interface ProductAttributeSchemaSummary {
  id: string;
  code: string;
  name: string;
}

export interface CreateProductAttributeSchemaPayload {
  code: string;
  name: string;
  description?: string;
}

export interface CreateCategoryAttributeGroupPayload {
  categoryId: string;
  code: string;
  label: string;
  position: number;
}

export interface SetCategorySchemaModePayload {
  categoryId: string;
  mode: string;
  schemaId?: string | null;
  cloneFromCategoryId?: string | null;
}

export type VariantAxisPolicy = 'forbidden' | 'allowed' | 'required';

export interface BindCategoryAttributePayload {
  categoryId: string;
  attributeId: string;
  groupCode?: string | null;
  bindingKind: string;
  isRequired?: boolean | null;
  isDisabled: boolean;
  position?: number | null;
  variantAxisPolicy?: VariantAxisPolicy;
  defaultVariantAxis?: boolean;
}

export interface BindSchemaAttributePayload {
  schemaId: string;
  attributeId: string;
  groupCode?: string | null;
  isRequired: boolean;
  isDisabled: boolean;
  position: number;
  variantAxisPolicy?: VariantAxisPolicy;
  defaultVariantAxis?: boolean;
}

export interface CreateProductAttributeSchemaGroupPayload {
  schemaId: string;
  code: string;
  label: string;
  position?: number;
}

export interface ProductAttributeOptionSummary {
  id: string;
  code: string;
  label: string;
  position: number;
}

export interface ProductEffectiveFormAttribute {
  attributeId: string;
  code: string;
  label: string;
  valueType: string;
  scope: 'product' | 'variant' | 'both';
  isLocalized: boolean;
  options: ProductAttributeOptionSummary[];
  groupCode: string | null;
  groupLabel: string | null;
  isRequired: boolean;
  isDisabled: boolean;
  position: number;
  source: string;
  variantAxisPolicy: string;
  defaultVariantAxis: boolean;
}

export interface ProductEffectiveForm {
  categoryId: string;
  detachedAttributeIds: string[];
  attributes: ProductEffectiveFormAttribute[];
}

export interface ProductImage {
  id: string;
  mediaId: string;
  url: string;
  altText: string | null;
  position: number;
}

export interface ProductVariantPrice {
  currencyCode: string;
  amount: string;
  compareAtAmount: string | null;
  discountPercent?: string | null;
  onSale?: boolean;
  priceListId?: string | null;
  channelId?: string | null;
  channelSlug?: string | null;
  minQuantity?: number | null;
  maxQuantity?: number | null;
}

export interface ActivePriceList {
  id: string;
  name: string;
  listType: string;
  channelId?: string | null;
  channelSlug?: string | null;
  ruleKind?: string | null;
  adjustmentPercent?: string | null;
}

export interface PricingAdjustmentPreview {
  kind: string;
  currencyCode: string;
  currentAmount: string;
  baseAmount: string;
  adjustmentPercent: string;
  adjustedAmount: string;
  compareAtAmount?: string | null;
  priceListId?: string | null;
  channelId?: string | null;
  channelSlug?: string | null;
}

export interface UpsertVariantPriceInput {
  currencyCode: string;
  amount: string;
  compareAtAmount?: string | null;
  priceListId?: string | null;
  channelId?: string | null;
  channelSlug?: string | null;
  minQuantity?: number | null;
  maxQuantity?: number | null;
}

export interface VariantDiscountInput {
  currencyCode: string;
  discountPercent: string;
  priceListId?: string | null;
  channelId?: string | null;
  channelSlug?: string | null;
}

export interface VariantAxisValueInput {
  attributeId: string;
  optionId: string;
}

export interface VariantAxisValue extends VariantAxisValueInput {
  code: string;
  label: string;
}

export interface ProductVariant {
  axisValues: VariantAxisValue[];
  combinationIdentity: string | null;
  id: string;
  revision: string;
  sku: string | null;
  barcode: string | null;
  shippingProfileSlug: string | null;
  title: string;
  inventoryQuantity: number;
  inventoryPolicy: string;
  inStock: boolean;
  prices: ProductVariantPrice[];
}

export interface ProductTranslation {
  locale: string;
  title: string;
  handle: string;
  description: string | null;
  metaTitle: string | null;
  metaDescription: string | null;
}

export interface AxisAllowedValue {
  optionId: string;
  value: string;
  position: number;
}

export interface VariantAxisConfig {
  id: string;
  attributeId: string;
  code: string;
  name: string;
  position: number;
  allowedValues: AxisAllowedValue[];
}

export interface VariantAxisDraftInput {
  attributeId: string;
  position?: number | null;
  allowedOptionIds?: string[] | null;
}

export interface SetVariantAxesInput {
  axes: VariantAxisDraftInput[];
  expectedState?: string | null;
  reassignments?: VariantAxisReassignmentInput[];
}

export interface VariantAxisReassignmentInput {
  variantId: string;
  /** Full tuple for the target axes, never a partial patch. */
  axisValues: VariantAxisValueInput[];
}

export type VariantAxesConflictKind =
  | 'missing_assignment'
  | 'duplicate_assignment'
  | 'unexpected_assignment'
  | 'value_not_allowed'
  | 'duplicate_combination'
  | 'multiple_default_variants';

export interface VariantAxesPreview {
  productId: string;
  productRevision: number;
  stateToken: string;
  variantCount: number;
  canApply: boolean;
  hasChanges: boolean;
  conflicts: Array<{
    kind: VariantAxesConflictKind;
    attributeId: string | null;
    optionId: string | null;
    variantIds: string[];
    hasMoreVariants: boolean;
  }>;
  hasMoreConflicts: boolean;
  variants: Array<{
    variantId: string;
    sku: string | null;
    currentValues: VariantAxisValueInput[];
    proposedValues: VariantAxisValueInput[];
    changes: boolean;
  }>;
}

export interface ProductDetail {
  id: string;
  status: string;
  sellerId: string | null;
  vendor: string | null;
  productType: string | null;
  shippingProfileSlug: string | null;
  primaryCategoryId: string | null;
  tags: string[];
  createdAt: string | null;
  updatedAt: string | null;
  publishedAt: string | null;
  revision: number;
  translations: ProductTranslation[];
  variantAxes: VariantAxisConfig[];
  variants: ProductVariant[];
  images: ProductImage[];
  brands?: ProductBrandItem[];
}

export interface ProductListItem {
  id: string;
  status: string;
  title: string;
  handle: string;
  sellerId: string | null;
  vendor: string | null;
  productType: string | null;
  shippingProfileSlug: string | null;
  primaryCategoryId?: string | null;
  tags: string[];
  createdAt: string | null;
  publishedAt: string | null;
}

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };

export type ProductAttributeValueOutputKind =
  | 'unset'
  | 'text'
  | 'integer'
  | 'decimal'
  | 'boolean'
  | 'date'
  | 'datetime'
  | 'select'
  | 'multiselect'
  | 'json';

export type ProductAttributeValueInputKind =
  | 'CLEAR'
  | 'TEXT'
  | 'INTEGER'
  | 'DECIMAL'
  | 'BOOLEAN'
  | 'DATE'
  | 'DATETIME'
  | 'SELECT'
  | 'MULTISELECT'
  | 'JSON';

export interface ProductAttributeValueItem {
  attributeId: string;
  kind: ProductAttributeValueOutputKind;
  text?: string | null;
  integer?: number | null;
  decimal?: string | null;
  boolean?: boolean | null;
  date?: string | null;
  datetime?: string | null;
  optionId?: string | null;
  optionIds?: string[] | null;
  json?: JsonValue | null;
  detached: boolean;
}

export interface ProductAttributeValuePatch {
  attributeId: string;
  kind: ProductAttributeValueInputKind;
  text?: string | null;
  integer?: number | null;
  decimal?: string | null;
  boolean?: boolean | null;
  date?: string | null;
  datetime?: string | null;
  optionId?: string | null;
  optionIds?: string[] | null;
  json?: JsonValue | null;
}

export type ProductRelationType =
  'CROSS_SELL' | 'UP_SELL' | 'RELATED' | 'ACCESSORY' | 'ALTERNATIVE';

export interface ProductRelation {
  id: string;
  productId: string;
  relatedProductId: string;
  relationType: ProductRelationType;
  position: number;
  metadata?: Record<string, unknown> | null;
  createdAt: string;
  updatedAt: string;
  relatedProduct?: {
    id: string;
    title: string;
    handle?: string;
    thumbnail?: string;
    sku?: string;
    status?: string;
    price?: string;
  };
}

export interface AddProductRelationInput {
  productId: string;
  relatedProductId: string;
  relationType: ProductRelationType;
  position?: number;
  metadata?: Record<string, unknown>;
}

export type BundleType = 'fixed' | 'flexible';
export type BundleStatus = 'draft' | 'active' | 'archived';
export type BundleDiscountType = 'none' | 'percentage' | 'fixed_amount';

export interface BundleItem {
  id: string;
  bundleId: string;
  productId: string;
  variantId?: string | null;
  quantity: number;
  isOptional: boolean;
  discountRate?: string | null;
  position: number;
  product?: {
    id: string;
    title: string;
    handle?: string;
    thumbnail?: string;
    price?: string;
  } | null;
  variant?: {
    id: string;
    title?: string | null;
    sku?: string | null;
  } | null;
}

export interface ProductBundle {
  id: string;
  tenantId: string;
  bundleProductId?: string | null;
  slug: string;
  name: string;
  description?: string | null;
  bundleType: BundleType | string;
  status: BundleStatus | string;
  discountType: BundleDiscountType | string;
  discountValue: string;
  metadata?: Record<string, unknown> | null;
  items: BundleItem[];
  createdAt: string;
  updatedAt: string;
}

export interface CreateBundleInput {
  bundleProductId?: string | null;
  slug: string;
  name: string;
  description?: string | null;
  bundleType: string;
  status: string;
  discountType: string;
  discountValue: string;
  metadata?: Record<string, unknown> | null;
}

export interface UpdateBundleInput {
  bundleProductId?: string | null;
  slug?: string | null;
  name?: string | null;
  description?: string | null;
  bundleType?: string | null;
  status?: string | null;
  discountType?: string | null;
  discountValue?: string | null;
  metadata?: Record<string, unknown> | null;
}

export interface AddBundleItemInput {
  bundleId: string;
  productId: string;
  variantId?: string | null;
  quantity?: number;
  isOptional?: boolean;
  discountRate?: string | null;
  position?: number;
}

export interface BundleListResponse {
  items: ProductBundle[];
  total: number;
  page: number;
  perPage: number;
}

/** Value batches composed into the same catalog save/receipt as the document. */
export interface ProductAttributeValueBatch {
  locale: string;
  patches: ProductAttributeValuePatch[];
}

export interface BrandSummary {
  id: string;
  tenantId?: string;
  slug: string;
  name: string;
  description?: string | null;
  websiteUrl?: string | null;
  logoMediaId?: string | null;
  isActive: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface BrandFilterInput {
  search?: string | null;
  isActive?: boolean | null;
  categoryId?: string | null;
  page?: number;
  perPage?: number;
}

export interface BrandListResponse {
  items: BrandSummary[];
  total: number;
  page: number;
  perPage: number;
}

export interface CreateBrandPayload {
  slug: string;
  name: string;
  description?: string | null;
  websiteUrl?: string | null;
  logoMediaId?: string | null;
  isActive?: boolean;
}

export interface UpdateBrandPayload {
  slug?: string | null;
  name?: string | null;
  description?: string | null;
  websiteUrl?: string | null;
  logoMediaId?: string | null;
  isActive?: boolean | null;
}

export interface ProductBrandItem {
  brandId: string;
  isPrimary: boolean;
  role: string;
  position: number;
  brand?: BrandSummary | null;
}
