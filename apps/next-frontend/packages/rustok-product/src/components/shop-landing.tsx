/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { ReactNode } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { forLocale } from "@rustok/next-fluent/server";
import { Input } from "@rustok/ui-controls";
import { Search } from "lucide-react";
import { Button } from "@/shared/ui/base/button";

/** Commerce overview heading and catalog navigation remain owner content. */
export async function ShopLanding({
  locale, catalogHref, decoration, languages = [], explicitLanguageNavigation = false,
}: {
  locale: string;
  catalogHref: string;
  decoration?: ReactNode;
  languages?: readonly { locale: string; href: string }[];
  explicitLanguageNavigation?: boolean;
}) {
  const catalog = await forLocale(locale, "Catalog");
  const storefront = await forLocale(locale, "Storefront");
  return (
    <section className="mx-auto max-w-7xl space-y-4 px-4 py-12 sm:px-6 lg:px-8">
      <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
        {catalog("shopTitle")}
      </h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{catalog("subtitle")}</p>
      {languages.length > 1 && (
        <nav aria-label={catalog("shopLanguages")} className="text-sm">
          <ul className="flex list-none flex-wrap gap-x-4 gap-y-1">
            {languages.map((language) => {
              const name = new Intl.DisplayNames([language.locale], { type: "language" })
                .of(language.locale) ?? language.locale;
              return (
                <li key={language.locale}>
                  {language.locale === locale ? (
                    <span aria-current="page" lang={language.locale} className="font-semibold">{name}</span>
                  ) : explicitLanguageNavigation ? (
                    <a href={language.href} hrefLang={language.locale} lang={language.locale} className="underline">{name}</a>
                  ) : (
                    <Link href={language.href} hrefLang={language.locale} lang={language.locale} className="underline">
                      {name}
                    </Link>
                  )}
                </li>
              );
            })}
          </ul>
        </nav>
      )}
      <form
        method="get"
        action={catalogHref}
        role="search"
        aria-label={catalog("searchSubmit")}
        className="flex max-w-2xl flex-col gap-2 sm:flex-row"
      >
        <Input
          type="search"
          name="search"
          required
          aria-label={catalog("searchPlaceholder")}
          placeholder={catalog("searchPlaceholder")}
          className="min-h-11 w-full min-w-0 bg-background"
        />
        <Button type="submit" size="lg" className="min-h-11">
          <Search aria-hidden="true" className="size-4" />
          {catalog("searchSubmit")}
        </Button>
      </form>
      <Button asChild variant="outline">
        <Link href={catalogHref}>{storefront("primaryCta")}</Link>
      </Button>
      {decoration}
    </section>
  );
}
