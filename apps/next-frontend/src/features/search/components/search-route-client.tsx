"use client";

import { SearchStorefrontPage, type SearchStorefrontPageProps } from "@rustok/search-frontend";
import { storefrontGraphql } from "@/shared/lib/graphql";

// Keep the GraphQL executor on the client side of the RSC boundary.
export function SearchRouteClient(props: Omit<SearchStorefrontPageProps, "graphql">) {
  return <SearchStorefrontPage {...props} graphql={storefrontGraphql} />;
}
