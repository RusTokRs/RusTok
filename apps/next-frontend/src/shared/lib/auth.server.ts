import { headers } from "next/headers";
import { storefrontAccessToken } from "@rustok/ui-auth/browser";

/** Server adapter for the same tenant-bound cookie admission as the browser.
 * Raw headers preserve duplicate names that a framework cookie map can erase.
 * The backend alone authenticates the returned bearer.
 */
export async function readStorefrontAccessToken(tenantSlug: string | null): Promise<string | undefined> {
  return storefrontAccessToken((await headers()).get("cookie") ?? "", tenantSlug);
}
