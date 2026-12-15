/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { registerStorefrontModule } from "@/modules/registry";
import { CatalogSection } from "./components/catalog-section";

export type {
  ProductCatalogFacet,
  ProductCatalogFacetValue,
  ProductCatalogSearchOption,
  ProductCatalogSearchOptions,
  StorefrontCatalogFilter,
  StorefrontEffectivePrice,
  StorefrontProductAttribute,
  StorefrontProductAttributeValue,
  StorefrontProductDetail,
  StorefrontProductListItem,
  StorefrontProductListPrice,
  StorefrontProductListResponse,
  StorefrontProductPrice,
  StorefrontProductPricing,
  StorefrontProductPricingDetail,
  StorefrontPriceSource,
  StorefrontPricingContext,
  StorefrontProductTranslation,
  StorefrontProductVariant,
  StorefrontVariantAxis,
  StorefrontVariantAxisValue,
} from "./api/types";

export type {
  CatalogFacetControls,
  CatalogFacetFiltersView,
  CatalogFacetLabels,
  CatalogFacetValueView,
  CatalogFacetView,
} from "./catalog/facets";

export {
  applyQueryPairs,
  buildCatalogFacetCodes,
  buildCatalogFacetFiltersView,
  buildCatalogFacetLabels,
  clearAttributeFilterCode,
  hasAttributeFilterForCode,
  isAttributeFilterSelected,
  parseAttributeFilters,
  serializeAttributeFilters,
  toggleAttributeFilter,
} from "./catalog/facets";

export type {
  ProductSpecificationLabels,
  ProductSpecificationRow,
} from "./catalog/specifications";

export {
  buildProductSpecificationLabels,
  buildProductSpecifications,
  formatSpecificationValue,
} from "./catalog/specifications";

export {
  fetchCatalogSearchOptions,
  fetchStorefrontCatalogFacets,
  fetchStorefrontProduct,
  fetchStorefrontProductPricing,
  fetchStorefrontProducts,
  storefrontProductHref,
  storefrontProductPath,
  storefrontProductSubject,
  loadStorefrontCatalog,
} from "./api/products";

export { parseBrandDirectorySearch } from "./catalog/brand-directory-search";
export { normalizeCatalogSort, parseCatalogView, parseCatalogPage, parseCatalogPageSize, parseCatalogTagId, parseCatalogBrandId, catalogNavigationParams } from "./catalog/pagination";

export { CatalogSection } from "./components/catalog-section";
export { ShopLanding } from "./components/shop-landing";
export { ShopCatalog, ShopCatalogCategories, ShopCatalogNewProducts, ShopOverviewUnavailable } from "./components/shop-catalog";
export { CatalogCategoryHeader } from "./components/catalog-category-header";
export { ProductCard } from "./components/product-card";
export { SameBrandProductsSection } from "./components/same-brand-products-section";
export { ProductBreadcrumbs, ProductCategoryMetadata, readVerifiedProductCategory } from "./components/product-breadcrumbs";
export {
  ProductDetailView,
  type ProductDetailViewProps,
} from "./components/product-detail-view";
export { ProductFilters } from "./components/product-filters";
export { CatalogReadUnavailable } from "./components/catalog-read-unavailable";
export { ProductGrid } from "./components/product-grid";

// Register module in storefront slot: home:afterHero
registerStorefrontModule({
  id: "product-featured-catalog",
  moduleSlug: "product",
  slot: "home:afterHero",
  order: 10,
  render: ({ locale, tenantSlug, searchParams }) => (
    <CatalogSection
      locale={locale}
      tenantSlug={tenantSlug}
      searchParams={searchParams}
    />
  ),
});

export * from "./catalog/buyer";

export { CatalogBrandDirectory } from "./components/catalog-brand-directory";

export { CatalogPriceControl } from "./components/catalog-price-control";
export { parseCatalogPriceRange } from "./catalog/price-range";
