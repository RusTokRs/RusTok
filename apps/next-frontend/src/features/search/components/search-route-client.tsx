"use client";

import { ProductCatalogSearchView, SearchStorefrontPage, productCatalogHref, type ProductCatalogRoute, type SearchStorefrontPageProps } from "@rustok/search-frontend";
import { storefrontGraphql } from "@/shared/lib/graphql";

// Keep the GraphQL executor on the client side of the RSC boundary.
export function SearchRouteClient({ catalog, ...props }: Omit<SearchStorefrontPageProps, "graphql"> & { catalog?: ProductCatalogRoute }) {
  if (catalog) {
    return <ProductCatalogSearchView key={`${props.tenantSlug}:${props.locale}:${productCatalogHref(catalog)}`} route={catalog} {...props} graphql={storefrontGraphql} />;
  }
  return <SearchStorefrontPage {...props} graphql={storefrontGraphql} />;
}
