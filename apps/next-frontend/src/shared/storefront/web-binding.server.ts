import { headers } from "next/headers";
import { resolveStorefrontWebBinding, storefrontWebDomainsConfigured } from "./web-binding";

export async function readStorefrontWebBinding() {
  if (!storefrontWebDomainsConfigured()) return null;
  return resolveStorefrontWebBinding((await headers()).get("host"));
}
