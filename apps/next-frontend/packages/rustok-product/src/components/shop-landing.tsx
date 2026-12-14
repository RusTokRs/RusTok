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
import Link from "next/link";
import { forLocale } from "@rustok/next-fluent/server";
import { localizedPath } from "@/shared/seo/site";
import { Button } from "@/shared/ui/base/button";

/** Commerce overview heading and catalog navigation remain owner content. */
export async function ShopLanding({ locale, decoration }: { locale: string; decoration?: ReactNode }) {
  const catalog = await forLocale(locale, "Catalog");
  const storefront = await forLocale(locale, "Storefront");
  return (
    <section className="mx-auto max-w-7xl space-y-4 px-4 py-12 sm:px-6 lg:px-8">
      <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
        {catalog("shopTitle")}
      </h1>
      <p className="max-w-2xl text-sm text-muted-foreground">{catalog("subtitle")}</p>
      {decoration}
      <Button asChild>
        <Link href={localizedPath(locale, "/products")}>{storefront("primaryCta")}</Link>
      </Button>
    </section>
  );
}
