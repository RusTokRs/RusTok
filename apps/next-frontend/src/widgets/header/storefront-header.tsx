/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
"use client";

import { useTranslations } from "@rustok/next-fluent/client";
import { SEARCH_SOURCE_LABELS, SEARCH_SOURCE_PARAM, visibleSearchSources } from "@rustok/search-frontend/src/scope";
import { useEnabledModulesContext } from "@/shared/lib/enabled-modules-context";
import { cleanStorefrontHref } from "@/shared/locale/public-path";
import { Button } from "@/shared/ui/base/button";

export function StorefrontHeader({ locale, clean }: { locale: string; clean: boolean }) {
  const t = useTranslations("Search");
  const { enabledModules } = useEnabledModulesContext();
  if (!enabledModules.includes("search")) return null;
  const searchSources = visibleSearchSources(enabledModules);

  const localePath = `/${encodeURIComponent(locale)}`;
  const action = cleanStorefrontHref(`${localePath}/search`, clean ? locale : "");

  return (
    <header className="border-b border-border bg-background">
      <div className="mx-auto flex max-w-7xl justify-end px-4 py-3 sm:px-6 lg:px-8">
        <form method="get" action={action} role="search" aria-label={t("siteTitle")}
          className="flex w-full min-w-0 items-center gap-2 sm:max-w-lg">
          {searchSources.length > 0 && (
            <select name={SEARCH_SOURCE_PARAM} defaultValue="" aria-label={t("scopeLabel")}
              className="h-9 max-w-28 min-w-0 rounded-md border border-input bg-background px-2 text-sm">
              <option value="">{t("scopeAll")}</option>
              {searchSources.map((source) => (
                <option key={source} value={source}>{t(SEARCH_SOURCE_LABELS[source])}</option>
              ))}
            </select>
          )}
          <input type="search" name="q" maxLength={256} required
            aria-label={t("siteTitle")} placeholder={t("headerPlaceholder")}
            className="h-9 min-w-0 flex-1 rounded-md border border-input bg-background px-3 text-sm" />
          <Button type="submit" size="sm" aria-label={t("siteTitle")}>{t("headerSubmit")}</Button>
        </form>
      </div>
    </header>
  );
}
