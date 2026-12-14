import { readStorefrontWebBinding } from "../storefront/web-binding.server";
import { buildSeoMetadata, type BuildSeoMetadataOptions } from "./metadata";
import { getSiteUrl } from "./site";

export async function getRequestSiteUrl(): Promise<string> {
  const web = await readStorefrontWebBinding();
  // Public multi-domain storefronts terminate TLS at their ingress.
  return web ? `https://${web.host}` : getSiteUrl();
}

export async function buildRequestSeoMetadata(options?: BuildSeoMetadataOptions) {
  return buildSeoMetadata({ ...options, siteUrl: await getRequestSiteUrl() });
}
