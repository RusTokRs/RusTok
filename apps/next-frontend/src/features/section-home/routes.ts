import { cache } from "react";
import { notFound, redirect } from "next/navigation";
import { locales } from "@/i18n-config";
import { fetchEnabledModules, getStorefrontTenantSlug } from "@/shared/api/modules";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { cleanStorefrontHref, STOREFRONT_LANGUAGE_QUERY } from "@/shared/locale/public-path";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { isShopSegment } from "@/features/shop/routes";

export type SectionIndex = "blog" | "forum";
export type SectionQuery = Record<string, string | string[] | undefined>;
const LEGACY_PATHS = { blog: "blog", forum: "modules/forum" } as const;

const FIELD = { blog: "blogSegment", forum: "forumSegment" } as const;
const QUERY = `
  query StorefrontHomepageWebRoutes {
    storefrontHomepageWebRoutes {
      defaultBlogSegment defaultForumSegment
      routes { locale blogSegment forumSegment }
    }
  }
`;

interface RawRoute {
  locale?: unknown;
  blogSegment?: unknown;
  forumSegment?: unknown;
}

const loadIndexModules = cache(fetchEnabledModules);

const loadSectionRoutes = cache(async (tenant: string) => {
  const response = await storefrontGraphql<{
    storefrontHomepageWebRoutes?: {
      defaultBlogSegment?: unknown;
      defaultForumSegment?: unknown;
      routes?: RawRoute[] | null;
    } | null;
  }>({ query: QUERY, tenant });
  const projection = response.data?.storefrontHomepageWebRoutes;
  if (response.errors?.length || !projection ||
      projection.defaultBlogSegment !== "blog" || projection.defaultForumSegment !== "forum" ||
      !Array.isArray(projection.routes)) throw new Error("Invalid section route projection.");
  const maps = { blog: new Map<string, string>(), forum: new Map<string, string>() };
  const seen = new Set<string>();
  for (const row of projection.routes) {
    if (!row || typeof row.locale !== "string" || seen.has(row.locale) ||
        !/^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/.test(row.locale)) throw new Error("Invalid route locale.");
    seen.add(row.locale);
    for (const section of ["blog", "forum"] as const) {
      const segment = row[FIELD[section]];
      if (segment === null) continue;
      if (!isShopSegment(segment)) throw new Error("Invalid section route.");
      if (locales.some((locale) => locale === row.locale)) maps[section].set(row.locale, segment === section ? LEGACY_PATHS[section] : segment);
    }
  }
  return maps;
});

export function sectionIndexHref(locale: string, path: string): string {
  return "/" + encodeURIComponent(locale) + "/" + path.split("/").map(encodeURIComponent).join("/");
}

export async function getSectionIndexHref(section: SectionIndex, locale: string) {
  const tenant = getStorefrontTenantSlug();
  const canonical = tenant ? await loadSectionRoutes(tenant).then(
    (routes) => routes[section].get(locale), () => undefined,
  ) : undefined;
  return sectionIndexHref(locale, canonical ?? LEGACY_PATHS[section]);
}

export async function resolveSectionIndex(
  locale: string, requested: string, legacySection?: SectionIndex,
) {
  if (!locales.some((item) => item === locale)) return null;
  const tenant = getStorefrontTenantSlug();
  if (!tenant) return null;

  const maps = await loadSectionRoutes(tenant).catch(() => null);
  if (maps) {
    const candidates = legacySection ? [legacySection] : ["blog", "forum"] as const;
    const matched = candidates.filter((section) =>
      maps[section].has(locale) && (legacySection || maps[section].get(locale) === requested),
    );
    if (matched.length !== 1) return null;
    const section = matched[0];
    return { section, canonical: maps[section].get(locale)!, routes: maps[section] };
  }

  // An unavailable projection cannot admit an alias. Preserve only the known
  // owner entry routes after an independent effective module admission check.
  if (!legacySection || (requested !== LEGACY_PATHS[legacySection] &&
      !(legacySection === "blog" && requested === "modules/blog"))) return null;
  const enabled = await loadIndexModules(tenant).catch(() => null);
  return enabled?.includes(legacySection)
    ? { section: legacySection, canonical: LEGACY_PATHS[legacySection], routes: new Map([[locale, LEGACY_PATHS[legacySection]]]) }
    : null;
}

export function resolveNativeSectionIndex(section: SectionIndex, locale: string) {
  return resolveSectionIndex(locale, LEGACY_PATHS[section], section);
}

export async function admitSectionIndex(
  locale: string, requested: string, query: SectionQuery, legacySection?: SectionIndex,
) {
  const result = await resolveSectionIndex(locale, requested, legacySection);
  if (!result) notFound();
  if (result.canonical !== requested) {
    const params = new URLSearchParams();
    for (const [key, values] of Object.entries(query)) {
      if (key === STOREFRONT_LANGUAGE_QUERY) continue;
      for (const value of typeof values === "string" ? [values] : values ?? []) {
        params.append(key, value);
      }
    }
    const prefix = sectionIndexHref(locale, result.canonical);
    const href = params.size ? prefix + "?" + params : prefix;
    const mode = await readStorefrontLocaleMode();
    redirect(mode === "shopper" ? cleanStorefrontHref(href, locale) : href);
  }
  return result;
}
