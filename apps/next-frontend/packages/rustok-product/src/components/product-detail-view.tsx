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

import { useId, useMemo } from "react";
import Link from "next/link";
import { ArrowLeft, Package } from "lucide-react";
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
import type { StorefrontProductImage } from "../api/types";

export type ProductDetailViewProps = ProductBuyerPanelProps;

function ProductGallery({
  images,
  title,
}: {
  images: StorefrontProductImage[];
  title: string;
}) {
  const t = useTranslations("Product");
  const group = useId();
  const renderImage = (image: StorefrontProductImage, index: number) => (
    // The Product owner resolves the source and alt text in the storefront locale.
    // eslint-disable-next-line @next/next/no-img-element
    <img
      src={image.url}
      alt={image.altText?.trim() || (index === 0 ? title : t("galleryImage", { number: index + 1 }))}
      loading={index === 0 ? "eager" : "lazy"}
      className="h-full w-full object-contain"
    />
  );
  const frame = "aspect-square min-w-0 items-center justify-center overflow-hidden rounded-xl border border-border bg-muted/30 p-4 sm:p-6";

  if (images.length === 0) {
    return (
      <div className={`flex flex-col gap-3 text-sm text-muted-foreground ${frame}`}>
        <Package aria-hidden="true" className="size-12" />
        <span>{t("galleryEmpty")}</span>
      </div>
    );
  }
  if (images.length === 1) {
    return <div className={`flex ${frame}`}>{renderImage(images[0], 0)}</div>;
  }

  return (
    <fieldset className="grid min-w-0 grid-cols-4 gap-2 sm:grid-cols-6">
      <legend className="sr-only">{t("galleryTitle")}</legend>
      {images.map((image, index) => {
        const id = `${group}-${index}`;
        return (
          <div key={id} className="contents">
            <input id={id} className="peer sr-only" name={group} type="radio" defaultChecked={index === 0} />
            <div className={`col-span-full row-start-1 hidden peer-checked:flex ${frame}`}>
              {renderImage(image, index)}
            </div>
            <label
              htmlFor={id}
              className="flex aspect-square min-w-0 cursor-pointer items-center justify-center overflow-hidden rounded-lg border border-border bg-card p-1.5 hover:border-primary peer-checked:border-primary peer-checked:ring-1 peer-checked:ring-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring"
            >
              <span className="sr-only">{t("galleryImage", { number: index + 1 })}</span>
              {/* eslint-disable-next-line @next/next/no-img-element */}
              <img src={image.url} alt="" loading="lazy" className="h-full w-full object-contain" />
            </label>
          </div>
        );
      })}
    </fieldset>
  );
}

export function ProductDetailView({
  product,
  locale,
  ...buyerProps
}: ProductDetailViewProps) {
  const t = useTranslations("Product");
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
          <ProductGallery key={product.id} images={product.images ?? []} title={title} />
        </div>
        <div className="min-w-0 space-y-3 self-start rounded-xl border border-border bg-card p-4 sm:p-6 lg:col-start-2 lg:row-start-2">
          <h2 className="text-lg font-semibold text-foreground">{t("purchaseTitle")}</h2>
          <ProductBuyerPanel {...buyerProps} product={product} locale={locale} />
        </div>
      </div>

      {(hasDescription || hasSpecs || product.tags.length > 0) && (
        <div className="space-y-6 rounded-xl border border-border bg-card p-4 sm:p-6">
          {hasDescription && (
            <section className="space-y-3">
              <h2 className="text-lg font-semibold text-foreground">{t("description")}</h2>
              <p className="whitespace-pre-line break-words text-sm leading-7 text-muted-foreground">
                {translation?.description}
              </p>
            </section>
          )}
          {hasSpecs && (
            <section className="space-y-3">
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
