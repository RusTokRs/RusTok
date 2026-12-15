/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

"use client";

import { useTransition } from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import { Input } from "@rustok/ui-controls";
import { Button } from "@/shared/ui/base/button";
import { useStorefrontRouter } from "@/shared/locale/shopper-navigation";
import { BRAND_DIRECTORY_SEARCH_LIMIT, parseBrandDirectorySearch } from "../catalog/brand-directory-search";

export function CatalogBrandSearch({ path, controls, search }: { path: string; controls: string; search: string }) {
  const router = useStorefrontRouter();
  const t = useTranslations("Catalog");
  const [pending, startTransition] = useTransition();
  return (
    <form role="search" aria-label={t("brandDirectorySearch")} className="flex min-w-0 flex-wrap items-center gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        const value = parseBrandDirectorySearch(new FormData(event.currentTarget).get("brand_search"));
        const params = new URLSearchParams(controls);
        if (value) params.set("brand_search", value);
        else params.delete("brand_search");
        const href = params.size ? path + "?" + params : path;
        startTransition(() => router.push(href));
      }}
    >
      <Input key={search} name="brand_search" type="search" defaultValue={search}
        maxLength={BRAND_DIRECTORY_SEARCH_LIMIT} aria-label={t("brandDirectorySearch")}
        placeholder={t("brandDirectorySearch")} className="min-w-0 flex-1" />
      <Button type="submit" variant="outline" size="sm" disabled={pending}>{t("brandDirectorySearch")}</Button>
    </form>
  );
}
