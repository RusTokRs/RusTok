import { headers } from "next/headers";
import { STOREFRONT_LOCALE_MODE_HEADER } from "./public-path";

export async function readStorefrontLocaleMode(): Promise<"explicit" | "shopper" | null> {
  const value = (await headers()).get(STOREFRONT_LOCALE_MODE_HEADER);
  return value === "explicit" || value === "shopper" ? value : null;
}
