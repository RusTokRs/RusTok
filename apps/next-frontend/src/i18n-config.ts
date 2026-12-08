import { canonicalizeLocale, matchSupportedLocale as matchCatalogLocale } from "@rustok/next-fluent/utils";

export const locales = ["en", "ru", "fr"] as const;
export type Locale = (typeof locales)[number];
export const defaultLocale = "en";

export function matchSupportedLocale(value?: string | null): Locale | undefined {
  if (!value || value.length > 64 || new TextEncoder().encode(value).byteLength > 64
      || value.trim().startsWith('"')) return undefined;
  const canonical = canonicalizeLocale(value);
  if (!canonical || canonical.length > 64) return undefined;
  const matched = matchCatalogLocale(canonical, locales);
  return locales.find((locale) => locale === matched);
}

export function resolveLocale(value?: string | null): Locale {
  return matchSupportedLocale(value) ?? defaultLocale;
}
