export const STOREFRONT_LOCALE_MODE_HEADER = "x-rustok-storefront-locale-mode";
export const STOREFRONT_LANGUAGE_QUERY = "storefront_language";
export const STOREFRONT_LOCALE_COOKIE = "rustok-storefront-locale";

/** Shopper links drop only their current, exact locale, never an external URL. */
export function cleanStorefrontHref(href: string, locale: string): string {
  if (!locale || !href.startsWith("/") || href.startsWith("//") || href.includes("\\")) return href;
  const index = href.search(/[?#]/);
  const pathname = index === -1 ? href : href.slice(0, index);
  const suffix = index === -1 ? "" : href.slice(index);
  if (new URLSearchParams(suffix.split("#", 1)[0]).has(STOREFRONT_LANGUAGE_QUERY)) return href;
  const prefix = "/" + locale;
  if (pathname !== prefix && !pathname.startsWith(prefix + "/")) return href;
  const path = pathname.slice(prefix.length) || "/";
  return path.startsWith("//") || /[\u0000-\u001f\u007f]/.test(path) ||
    path.split("/").some((segment) => segment === "." || segment === "..")
    ? href
    : path + suffix;
}

/** Always construct inner navigation from a validated local segment and path. */
export function storefrontLanguageHref(href: string): string {
  if (!href.startsWith("/") || href.startsWith("//") || href.includes("\\")) return href;
  const url = new URL(href, "https://shopper.invalid");
  url.searchParams.set(STOREFRONT_LANGUAGE_QUERY, "1");
  return url.pathname + url.search + url.hash;
}
