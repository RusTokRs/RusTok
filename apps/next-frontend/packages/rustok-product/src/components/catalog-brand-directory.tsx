/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

import { forLocale } from "@rustok/next-fluent/server";
import Link from "@/shared/locale/shopper-navigation";
import { Button } from "@/shared/ui/base/button";
import { fetchStorefrontCatalogBrands } from "../api/brand-directory";
import { parseBrandDirectorySearch } from "../catalog/brand-directory-search";
import { CatalogBrandSearch } from "./catalog-brand-search";

export async function CatalogBrandDirectory({ locale, tenantSlug, path, controls, currentBrand, rawSearch }: {
  locale: string;
  tenantSlug: string | null;
  path: string;
  controls: string;
  currentBrand?: string;
  rawSearch: unknown;
}) {
  const search = parseBrandDirectorySearch(rawSearch);
  const directory = await fetchStorefrontCatalogBrands(locale, tenantSlug, search).catch(() => null);
  if (!directory) return null;
  const t = await forLocale(locale, "Catalog");

  function brandHref(brandId?: string) {
    const params = new URLSearchParams(controls);
    params.delete("page");
    if (brandId) params.set("brand_id", brandId);
    else params.delete("brand_id");
    if (search) params.set("brand_search", search);
    return params.size ? path + "?" + params : path;
  }

  return (
    <section aria-labelledby="catalog-brand-directory" className="space-y-2 border-t border-border pt-3">
      <h2 id="catalog-brand-directory" className="text-sm font-semibold">{t("brandDirectoryTitle")}</h2>
      <CatalogBrandSearch path={path} controls={controls} search={search} />
      <ul className="list-none space-y-1">
        {directory.entries.map(({ id, name }) => (
          <li key={id}>
            <Button asChild variant={currentBrand === id ? "secondary" : "ghost"} size="sm"
              className="h-auto w-full justify-start whitespace-normal text-start">
              <Link href={brandHref(id)} aria-current={currentBrand === id ? "true" : undefined} prefetch={false}>
                <bdi className="min-w-0 [overflow-wrap:anywhere]">{name}</bdi>
              </Link>
            </Button>
          </li>
        ))}
      </ul>
      {!directory.entries.length && <p className="text-sm text-muted-foreground">{t("brandDirectoryEmpty")}</p>}
      {directory.hasMore && <p className="text-sm text-muted-foreground">{t("brandDirectoryMore")}</p>}
      {currentBrand && (
        <Button asChild variant="outline" size="sm">
          <Link href={brandHref()} prefetch={false}>{t("removeBrandFilter")}</Link>
        </Button>
      )}
    </section>
  );
}
