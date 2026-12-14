import { locales, type Locale } from "../../i18n-config";
import { storefrontWebHeaders, type StorefrontWebBinding } from "../storefront/web-binding";

export type HiddenLocalePolicy = { defaultLocale: Locale; enabledLocales: readonly Locale[] };

const SITE_LANGUAGE_QUERY = `
  query PublicStorefrontLanguagePolicy {
    currentTenant {
      slug
      siteLanguageSelection { defaultLocale hideLocalePrefix enabledLanguages { locale } }
    }
  }
`;

/** Do not opt in from an incoming header or the development default tenant. */
export async function readHiddenLocalePolicy(web?: StorefrontWebBinding | null): Promise<HiddenLocalePolicy | null> {
  const binding = web?.tenant ?? process.env.NEXT_PUBLIC_TENANT_SLUG;
  const api = web?.apiOrigin ?? process.env.RUSTOK_API_URL ?? process.env.NEXT_PUBLIC_API_URL;
  if (!binding || !/^[a-z0-9][a-z0-9-]{0,62}$/.test(binding) || !api) return null;
  try {
    const base = new URL(api);
    if (base.protocol !== "http:" && base.protocol !== "https:") return null;
    const response = await fetch(new URL("/api/graphql", base), {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(web ? storefrontWebHeaders(web) : { "X-Tenant-Slug": binding }),
      },
      body: JSON.stringify({ query: SITE_LANGUAGE_QUERY }),
      cache: "no-store",
      redirect: "error",
      signal: AbortSignal.timeout(1800),
    });
    if (!response.ok) return null;
    const result = await response.json();
    const tenant = result?.data?.currentTenant;
    const policy = tenant?.siteLanguageSelection;
    if (result?.errors?.length || tenant?.slug !== binding ||
        policy?.hideLocalePrefix !== true || !Array.isArray(policy.enabledLanguages)) return null;
    const enabledLocales = locales.filter((locale) =>
      policy.enabledLanguages.some((entry: { locale?: unknown } | null) => entry?.locale === locale));
    const defaultLocale = enabledLocales.find((locale) => locale === policy.defaultLocale);
    return defaultLocale ? { defaultLocale, enabledLocales } : null;
  } catch {
    return null;
  }
}
