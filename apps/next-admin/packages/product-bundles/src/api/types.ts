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
