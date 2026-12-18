"use client";

import { ProductCatalogSearchView, SearchStorefrontPage, productCatalogHref, type ProductCatalogRoute, type SearchStorefrontPageProps } from "@rustok/search-frontend";
import { useTranslations } from "@rustok/next-fluent/client";
import type { SearchSourceModule } from "@rustok/search-frontend/src/scope";
import { useEnabledModulesContext } from "@/shared/lib/enabled-modules-context";
import { storefrontGraphql } from "@/shared/lib/graphql";

// Keep the GraphQL executor on the client side of the RSC boundary.
export function SearchRouteClient({ catalog, sourceModule, ...props }:
  Omit<SearchStorefrontPageProps, "graphql" | "sourceModule"> & {
    catalog?: ProductCatalogRoute;
    sourceModule?: SearchSourceModule | null;
  }
) {
  const t = useTranslations("Search");
  const { enabledModules } = useEnabledModulesContext();
  if (catalog) {
    return <ProductCatalogSearchView key={`${props.tenantSlug}:${props.locale}:${productCatalogHref(catalog)}`} route={catalog} {...props} graphql={storefrontGraphql} />;
  }
  if (sourceModule === null || (sourceModule && !enabledModules.includes(sourceModule))) {
    return <p role="alert" className="rounded-lg border border-border p-4">{t("scopeUnavailable")}</p>;
  }
  return <SearchStorefrontPage key={sourceModule ?? "all"} {...props} sourceModule={sourceModule} graphql={storefrontGraphql} />;
}
