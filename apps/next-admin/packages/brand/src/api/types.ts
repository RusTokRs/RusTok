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
