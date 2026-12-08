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
