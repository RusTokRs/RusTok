import {
  canonicalizeLocale,
  matchSupportedLocale as matchCatalogLocale
} from '@rustok/next-fluent/utils';

import { acceptedLanguageRanges } from './accept-language';

export const locales = ['en', 'ru'] as const;
export type Locale = (typeof locales)[number];

export const defaultLocale: Locale = 'en';
export const EFFECTIVE_LOCALE_HEADER = 'x-rustok-effective-locale';
export const LOCALE_COOKIE = 'rustok-admin-locale';

export const localeLabels: Record<Locale, string> = {
  en: 'English',
  ru: 'Русский'
};

export function matchSupportedLocale(
  value?: string | null
): Locale | undefined {
  // Preserve the owner's raw and canonical 64-byte identity bounds before
  // using the shared next-fluent catalog matcher. Quoted cookie syntax is not
  // a locale identifier at this boundary.
  if (
    !value ||
    value.length > 64 ||
    new TextEncoder().encode(value).byteLength > 64 ||
    value.trim().startsWith('"')
  )
    return undefined;
  const canonical = canonicalizeLocale(value);
  if (!canonical || canonical.length > 64) return undefined;
  const matched = matchCatalogLocale(canonical, locales);
  return locales.find((locale) => locale === matched);
}

export function resolveLocale(value?: string | null): Locale {
  return matchSupportedLocale(value) ?? defaultLocale;
}

/** Host-owned selection: invalid explicit preferences do not mask lower ones. */
export function resolveEffectiveLocale({
  query,
  cookie,
  effectiveHeader,
  acceptLanguage
}: {
  query?: string | null;
  cookie?: string | null;
  effectiveHeader?: string | null;
  acceptLanguage?: string | null;
}): Locale {
  const explicit =
    matchSupportedLocale(query) ??
    matchSupportedLocale(cookie) ??
    matchSupportedLocale(effectiveHeader);
  if (explicit) return explicit;

  for (const range of acceptedLanguageRanges(acceptLanguage)) {
    const matched = matchSupportedLocale(range);
    if (matched) return matched;
  }
  return defaultLocale;
}
