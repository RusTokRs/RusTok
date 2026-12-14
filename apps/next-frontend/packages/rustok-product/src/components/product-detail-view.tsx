/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

"use client";

import { useCallback, useId, useMemo, useState } from "react";
import Link from "next/link";
import { ArrowLeft, ChevronLeft, ChevronRight, Maximize2, Package } from "lucide-react";
import { Button } from "@/shared/ui/base/button";
import { useTranslations } from "@rustok/next-fluent/client";
import {
  ProductBuyerPanel,
  type ProductBuyerPanelProps,
} from "./product-buyer-panel";
import {
  buildProductSpecificationLabels,
  buildProductSpecifications,
} from "../catalog/specifications";
import { storefrontCatalogReturnHref } from "../catalog/pagination";
import type { StorefrontProductImage, StorefrontProductVariant } from "../api/types";

export type ProductDetailViewProps = ProductBuyerPanelProps;

function ProductGallery({
  images: ownerImages,
  title,
  preferredImageId,
}: {
  images: StorefrontProductImage[];
  title: string;
  preferredImageId: string | null;
}) {
  const t = useTranslations("Product");
  const group = useId();
  // Stable sorting preserves Product's attachment ordering when positions tie.
  const images = useMemo(
    () => ownerImages.filter((image) => image.url.trim()).sort((left, right) => left.position - right.position),
    [ownerImages],
  );
  // One Media asset can back more than one Product attachment (with different alt text).
  const [manualImageId, setManualImageId] = useState<string | null>(null);
  const activeIndex = Math.max(
    0,
    images.findIndex((image) => image.id === (manualImageId ?? preferredImageId)),
  );
  const active = images[activeIndex];
  const frame = "aspect-square min-w-0 items-center justify-center overflow-hidden rounded-xl border border-border bg-muted/30 p-4 sm:p-6";

  if (!active) {
    return (
      <div className={`flex flex-col gap-3 text-sm text-muted-foreground ${frame}`}>
        <Package aria-hidden="true" className="size-12" />
        <span>{t("galleryEmpty")}</span>
      </div>
    );
  }

  // The owner orders the published media, including the featured item first.
  const move = (offset: number) => {
    const target = (activeIndex + offset + images.length) % images.length;
    setManualImageId(images[target].id);
  };
  const canOpenImage =
    active.url.startsWith("https://") ||
    active.url.startsWith("http://") ||
    (active.url.startsWith("/") &&
      !active.url.startsWith("//") &&
      !active.url.includes(String.fromCharCode(92)) &&
      !/[\r\n\t]/.test(active.url));

  return (
    <section aria-label={t("galleryTitle")} className={images.length > 1 ? "grid min-w-0 gap-3 sm:grid-cols-[4.25rem_minmax(0,1fr)]" : "min-w-0"}>
      <div className="relative min-w-0 sm:col-start-2">
        <div className={`flex ${frame}`}>
          {/* The Product owner resolves each image URL and localized alt text. */}
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img
            src={active.url}
            alt={active.altText?.trim() || (activeIndex === 0 ? title : t("galleryImage", { number: activeIndex + 1 }))}
            loading="eager"
            fetchPriority={activeIndex === 0 ? "high" : "auto"}
            className="h-full w-full object-contain"
          />
        </div>
        {canOpenImage && (
          <Button asChild variant="outline" size="icon" className="absolute end-2 top-2">
            <a href={active.url} target="_blank" rel="noopener noreferrer" aria-label={t("galleryOpenImage")}>
              <Maximize2 aria-hidden="true" />
            </a>
          </Button>
        )}
        {images.length > 1 && (
          <div className="mt-2 flex items-center justify-center gap-3">
            <Button type="button" variant="outline" size="icon" aria-label={t("galleryPrevious")} onClick={() => move(-1)}>
              <ChevronLeft aria-hidden="true" className="rtl:rotate-180" />
            </Button>
            <span aria-live="polite" aria-atomic="true" className="min-w-14 text-center text-sm tabular-nums text-muted-foreground">
              {activeIndex + 1} / {images.length}
            </span>
            <Button type="button" variant="outline" size="icon" aria-label={t("galleryNext")} onClick={() => move(1)}>
              <ChevronRight aria-hidden="true" className="rtl:rotate-180" />
            </Button>
          </div>
        )}
      </div>

      {images.length > 1 && (
        <fieldset className="min-w-0 sm:col-start-1 sm:row-start-1">
          <legend className="sr-only">{t("galleryTitle")}</legend>
          <div className="flex gap-2 overflow-auto p-1 sm:max-h-[min(55vw,28rem)] sm:flex-col">
            {images.map((image, index) => {
              const id = `${group}-${index}`;
              return (
                <div key={image.id} className="shrink-0">
                  <input
                    id={id}
                    className="peer sr-only"
                    name={group}
                    type="radio"
                    checked={activeIndex === index}
                    onChange={() => setManualImageId(image.id)}
                  />
                  <label
                    htmlFor={id}
                    className="flex size-14 cursor-pointer items-center justify-center overflow-hidden rounded-lg border border-border bg-card p-1 hover:border-primary peer-checked:border-primary peer-checked:ring-1 peer-checked:ring-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring"
                  >
                    <span className="sr-only">
                      {t("galleryImage", { number: index + 1 })}
                      {image.altText?.trim() && `: ${image.altText.trim()}`}
                    </span>
                    {/* eslint-disable-next-line @next/next/no-img-element */}
                    <img src={image.url} alt="" loading="lazy" className="h-full w-full object-contain" />
                  </label>
                </div>
              );
            })}
          </div>
        </fieldset>
      )}
    </section>
  );
}

export function ProductDetailView({
  product,
  locale,
  ...buyerProps
}: ProductDetailViewProps) {
  const t = useTranslations("Product");
  const initialRoute = buyerProps.initialRoute;
  const [observedVariant, setObservedVariant] = useState<{
    product: typeof product;
    route: typeof initialRoute;
    variant: StorefrontProductVariant | null;
  } | null>(null);
  const onSelectedVariantChange = useCallback((variant: StorefrontProductVariant | null) => {
    setObservedVariant({ product, route: initialRoute, variant });
  }, [product, initialRoute]);
  const selectedVariant =
    observedVariant?.product === product && observedVariant.route === initialRoute
      ? observedVariant.variant
      : initialRoute?.selection.status === "selected"
        ? initialRoute.selection.variant
        : null;
  const preferredImageId = selectedVariant?.imageId ?? null;
  const isBundle =
    product.productType?.toLowerCase() === "bundle" ||
    product.tags.some((tag) => tag.toLowerCase() === "bundle");
  const specificationLabels = useMemo(
    () => buildProductSpecificationLabels(locale),
    [locale],
  );
  const specifications = useMemo(
    () => buildProductSpecifications(product, specificationLabels),
    [product, specificationLabels],
  );
  const translation =
    product.translations.find((value) => value.locale === locale) ??
    product.translations[0];
  const title = translation?.title || product.handle || t("untitled");
  const hasDescription = Boolean(translation?.description?.trim());
  const hasSpecs = specifications.length > 0;
  const descriptionId = `product-description-${product.id}`;
  const specsId = `product-specifications-${product.id}`;

  return (
    <article className="space-y-6 pb-12">
      <Link
        href={storefrontCatalogReturnHref(locale, buyerProps.initialSearch)}
        className="inline-flex items-center gap-1.5 rounded text-sm font-medium text-muted-foreground transition hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
      >
        <ArrowLeft aria-hidden="true" className="size-4 rtl:rotate-180" />
        {t("backToCatalog")}
      </Link>

      <div className="grid min-w-0 gap-5 lg:grid-cols-2 lg:gap-x-8">
        <header className="min-w-0 space-y-2 lg:col-start-2 lg:row-start-1">
          <div className="flex flex-wrap items-center gap-2">
            {product.vendor && (
              <p className="text-sm font-medium text-muted-foreground">{product.vendor}</p>
            )}
            {isBundle && (
              <span className="rounded bg-secondary px-2 py-1 text-xs font-medium text-secondary-foreground">
                {t("bundleBadge")}
              </span>
            )}
          </div>
          <h1 className="break-words text-2xl font-bold text-foreground sm:text-3xl">{title}</h1>
        </header>
        <div className="min-w-0 lg:col-start-1 lg:row-span-2 lg:row-start-1">
          <ProductGallery
            key={JSON.stringify([product.id, selectedVariant?.id, preferredImageId])}
            images={product.images ?? []}
            title={title}
            preferredImageId={preferredImageId}
          />
        </div>
        <div className="min-w-0 space-y-3 self-start rounded-xl border border-border bg-card p-4 sm:p-6 lg:col-start-2 lg:row-start-2">
          <h2 className="text-lg font-semibold text-foreground">{t("purchaseTitle")}</h2>
          <ProductBuyerPanel
            {...buyerProps}
            product={product}
            locale={locale}
            onSelectedVariantChange={onSelectedVariantChange}
          />
        </div>
      </div>

      {(hasDescription || hasSpecs || product.tags.length > 0) && (
        <div className="space-y-6 rounded-xl border border-border bg-card p-4 sm:p-6">
          {hasDescription && hasSpecs && (
            <nav aria-label={t("pageSections")} className="flex flex-wrap gap-2 border-b border-border pb-3">
              <Button asChild size="sm" variant="outline">
                <a href={`#${descriptionId}`}>{t("description")}</a>
              </Button>
              <Button asChild size="sm" variant="outline">
                <a href={`#${specsId}`}>{specificationLabels.title}</a>
              </Button>
            </nav>
          )}
          {hasDescription && (
            <section id={descriptionId} className="scroll-mt-24 space-y-3">
              <h2 className="text-lg font-semibold text-foreground">{t("description")}</h2>
              <p className="whitespace-pre-line break-words text-sm leading-7 text-muted-foreground">
                {translation?.description}
              </p>
            </section>
          )}
          {hasSpecs && (
            <section id={specsId} className="scroll-mt-24 space-y-3">
              <h2 className="text-lg font-semibold text-foreground">{specificationLabels.title}</h2>
              <dl className="divide-y divide-border rounded-lg border border-border">
                {specifications.map((row) => (
                  <div key={row.code} className="grid min-w-0 gap-1 px-4 py-3 text-sm sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)] sm:gap-4">
                    <dt className="break-words font-medium text-foreground">{row.label}</dt>
                    <dd className="break-words text-muted-foreground">{row.value}</dd>
                  </div>
                ))}
              </dl>
            </section>
          )}
          {product.tags.length > 0 && (
            <ul className="flex flex-wrap gap-2">
              {product.tags.map((tag, index) => (
                <li key={`${tag}-${index}`} className="break-all rounded border border-border px-2 py-1 text-xs text-muted-foreground">#{tag}</li>
              ))}
            </ul>
          )}
        </div>
      )}
    </article>
  );
}
