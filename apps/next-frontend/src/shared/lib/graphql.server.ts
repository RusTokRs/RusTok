import type { FrontendGraphqlOptions, GraphqlResponse } from "./graphql";
import { storefrontGraphql as executeGraphql } from "./graphql";
import { storefrontWebHeaders } from "../storefront/web-binding";
import { readStorefrontWebBinding } from "../storefront/web-binding.server";

export async function storefrontGraphql<T, V = Record<string, unknown>>(
  options: FrontendGraphqlOptions<V>,
): Promise<GraphqlResponse<T>> {
  const binding = await readStorefrontWebBinding();
  if (!binding) return executeGraphql(options);
  if (options.tenant && options.tenant !== binding.tenant) throw new Error("Storefront tenant binding mismatch.");
  return executeGraphql(
    { ...options, tenant: binding.tenant, baseUrl: binding.apiOrigin },
    { headers: storefrontWebHeaders(binding) },
  );
}
