/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

"use client";

import { useId, useState, useTransition } from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import Link, { useStorefrontRouter } from "@/shared/locale/shopper-navigation";
import { Input, Label } from "@rustok/ui-controls";
import { Button } from "@/shared/ui/base/button";
import { parseCatalogPriceRange, type CatalogPriceRange } from "../catalog/price-range";

export function CatalogPriceControl({ path, controls, currency, range, available }: {
  path: string;
  controls: string;
  currency?: string;
  range?: CatalogPriceRange;
  available: boolean;
}) {
  const t = useTranslations("Catalog");
  const router = useStorefrontRouter();
  const id = useId();
  const [pending, startTransition] = useTransition();
  const [invalid, setInvalid] = useState(false);
  if (!available && !range) return null;
  const clear = new URLSearchParams(controls);
  clear.delete("min_price");
  clear.delete("max_price");
  clear.delete("page");
  const href = (params: URLSearchParams) => params.size ? path + "?" + params : path;

  return (
    <section aria-labelledby={id} className="space-y-2 border-t border-border pt-3">
      <h2 id={id} className="text-sm font-semibold">{t("priceRangeTitle")}</h2>
      {available ? (
        <form className="grid gap-2" onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          const read = (name: string) => (data.get(name) as string | null)?.trim() || undefined;
          const code = read("currency");
          const result = parseCatalogPriceRange(
            read("min_price")?.replace(",", "."), read("max_price")?.replace(",", "."), code,
          );
          if (!code || result.kind !== "active") { setInvalid(true); return; }
          setInvalid(false);
          const params = new URLSearchParams(clear);
          params.set("currency", code.toUpperCase());
          if (result.range.minPrice !== undefined) params.set("min_price", result.range.minPrice);
          if (result.range.maxPrice !== undefined) params.set("max_price", result.range.maxPrice);
          startTransition(() => router.push(href(params)));
        }}>
          <Label htmlFor={id + "-currency"}>{t("priceRangeCurrency")}</Label>
          <Input id={id + "-currency"} name="currency" defaultValue={currency ?? ""}
            autoCapitalize="characters" required maxLength={3} pattern="[A-Za-z]{3}" />
          <Label htmlFor={id + "-min"}>{t("priceRangeMin")}</Label>
          <Input id={id + "-min"} name="min_price" inputMode="decimal" dir="ltr" maxLength={17} defaultValue={range?.minPrice ?? ""} />
          <Label htmlFor={id + "-max"}>{t("priceRangeMax")}</Label>
          <Input id={id + "-max"} name="max_price" inputMode="decimal" dir="ltr" maxLength={17} defaultValue={range?.maxPrice ?? ""} />
          {invalid && <p role="alert" className="text-sm">{t("priceRangeInvalid")}</p>}
          <Button type="submit" variant="outline" size="sm" disabled={pending}>{t("priceRangeApply")}</Button>
        </form>
      ) : <p className="text-sm text-muted-foreground">{t("priceRangeUnavailable")}</p>}
      {range && (
        <Button asChild variant="outline" size="sm">
          <Link href={href(clear)} prefetch={false}>{t("priceRangeClear")}</Link>
        </Button>
      )}
    </section>
  );
}
