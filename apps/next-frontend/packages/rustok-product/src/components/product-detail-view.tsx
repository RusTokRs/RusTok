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

import { type ReactNode, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { localizedPath } from "@/shared/seo/site";
import { ArrowLeft, ChevronLeft, ChevronRight, ExternalLink, Package, X, ZoomIn } from "lucide-react";
import { Button } from "@/shared/ui/base/button";
import { useTranslations } from "@rustok/next-fluent/client";
import "./product-gallery.css";
import {
  ProductBuyerPanel,
  type ProductBuyerPanelProps,
} from "./product-buyer-panel";
import {
  buildProductSpecificationLabels,
  buildProductSpecifications,
} from "../catalog/specifications";
import { parseCatalogTagId, storefrontCatalogReturnHref } from "../catalog/pagination";
import { storefrontProductTranslation } from "../catalog/localized-product";
import { ProductShareLink } from "./product-share-link";
import { ProductDetailSections } from "./product-detail-sections";
import type { StorefrontProductImage, StorefrontProductVariant } from "../api/types";

export type ProductDetailViewProps = ProductBuyerPanelProps & {
  categoryMetadata?: ReactNode;
  sameBrand?: ReactNode;
};

function admittedPrimaryBrand({ brands: links, primaryBrand: brand }: ProductDetailViewProps["product"]): { id: string; name: string } | null {
  if (!Array.isArray(links)) return null;
  const primary = links.filter((link) => link?.isPrimary === true);
  if (primary.length !== 1) return null;
  const { brandId } = primary[0];
  if (typeof brandId !== "string" || brandId.length !== 36 ||
      brandId === "00000000-0000-0000-0000-000000000000" ||
      !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(brandId) ||
      brand?.id !== brandId || typeof brand.name !== "string") return null;
  const name = brand.name.trim();
  return name ? { id: brandId, name } : null;
}

function isOriginalImageLink(url: string): boolean {
  return (
    url.startsWith("https://") ||
    url.startsWith("http://") ||
    (url.startsWith("/") &&
      !url.startsWith("//") &&
      !url.includes(String.fromCharCode(92)) &&
      !/[\r\n\t]/.test(url))
  );
}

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
  const dialogRef = useRef<HTMLDialogElement>(null);
  const triggerRef = useRef<HTMLAnchorElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [lightboxImageId, setLightboxImageId] = useState<string | null>(null);
  const [zoomedPhoto, setZoomedPhoto] = useState<{ id: string; url: string } | null>(null);
  const photoViewport = useRef<HTMLDivElement>(null);
  const swipeStart = useRef<{ pointerId: number; x: number; y: number } | null>(null);
  const setPhotoViewport = useCallback((viewport: HTMLDivElement | null) => {
    swipeStart.current = null;
    photoViewport.current = viewport;
    if (viewport?.dataset.zoomed === "true") {
      viewport.scrollLeft = (viewport.scrollWidth - viewport.clientWidth) / 2;
      viewport.scrollTop = (viewport.scrollHeight - viewport.clientHeight) / 2;
    }
  }, []);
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
  const thumbnailRail = useRef<HTMLDivElement>(null);
  const activeThumbnail = useRef<HTMLLabelElement>(null);
  useEffect(() => {
    const rail = thumbnailRail.current;
    const thumbnail = activeThumbnail.current;
    if (!rail || !thumbnail) return;
    const viewport = rail.getBoundingClientRect();
    const tile = thumbnail.getBoundingClientRect();
    const x = tile.left < viewport.left ? tile.left - viewport.left - 4
      : tile.right > viewport.right ? tile.right - viewport.right + 4 : 0;
    const y = tile.top < viewport.top ? tile.top - viewport.top - 4
      : tile.bottom > viewport.bottom ? tile.bottom - viewport.bottom + 4 : 0;
    // Keep selection in view without scrolling the page or moving keyboard focus.
    if (x || y) rail.scrollBy({ left: x, top: y, behavior: "instant" });
  }, [active?.id]);
  const frame = "aspect-square min-w-0 items-center justify-center overflow-hidden rounded-lg bg-card";

  if (!active) {
    return (
      <div className={`flex flex-col gap-3 border border-border bg-muted/30 p-4 text-sm text-muted-foreground ${frame}`}>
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
  const lightboxIndex = Math.max(
    0,
    images.findIndex((image) => image.id === lightboxImageId),
  );
  const lightboxImage = lightboxImageId === null ? null : images[lightboxIndex];
  const isZoomed = Boolean(lightboxImage && zoomedPhoto?.id === lightboxImage.id &&
    zoomedPhoto?.url === lightboxImage.url);
  const canSwipe = !isZoomed && images.length > 1;
  const moveLightbox = (offset: number) => {
    swipeStart.current = null;
    const target = (lightboxIndex + offset + images.length) % images.length;
    setZoomedPhoto(null);
    setLightboxImageId(images[target].id);
  };
  const moveLightboxHorizontally = (direction: number, dialog: HTMLDialogElement) => {
    const rtl = window.getComputedStyle(dialog).direction === "rtl";
    moveLightbox(rtl ? -direction : direction);
  };
  const imageAlt = (image: StorefrontProductImage, index: number) =>
    image.altText?.trim() || (index === 0 ? title : t("galleryImage", { number: index + 1 }));

  const mainPhoto = (
    // The Product owner resolves each image URL and localized alt text.
    // eslint-disable-next-line @next/next/no-img-element
    <img
      src={active.url}
      alt={imageAlt(active, activeIndex)}
      loading="eager"
      fetchPriority={activeIndex === 0 ? "high" : "auto"}
      className="h-full w-full object-contain"
    />
  );
  const lightboxTool = "size-11 shrink-0 rounded-none bg-transparent text-white hover:bg-white/20 hover:text-white focus-visible:ring-white";
  const lightboxArrow = "pointer-events-auto size-11 shrink-0 rounded-full bg-black/45 text-white hover:bg-black/70 hover:text-white focus-visible:ring-white";

  return (
    <section aria-label={t("galleryTitle")} className={images.length > 1 ? "grid min-w-0 gap-2 md:grid-cols-[5rem_minmax(0,1fr)]" : "min-w-0"}>
      <div className={images.length > 1 ? "relative min-w-0 md:col-start-2 md:row-start-1" : "relative min-w-0"}>
        {isOriginalImageLink(active.url) ? (
          <a
            ref={triggerRef}
            href={active.url}
            target="_blank"
            rel="noopener noreferrer"
            aria-label={`${t("galleryEnlarge")}: ${imageAlt(active, activeIndex)}`}
            aria-haspopup="dialog"
            className={`flex cursor-zoom-in focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring ${frame}`}
            onClick={(event) => {
              if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
              const dialog = dialogRef.current;
              if (!dialog || typeof dialog.showModal !== "function") return;
              try {
                dialog.showModal();
              } catch {
                // Modified clicks and browsers without modal support retain the original link.
                return;
              }
              event.preventDefault();
              setZoomedPhoto(null);
              setLightboxImageId(active.id);
              closeRef.current?.focus();
            }}
          >
            {mainPhoto}
          </a>
        ) : <div className={`flex ${frame}`}>{mainPhoto}</div>}
        {images.length > 1 && (
          <>
            <div className="pointer-events-none absolute inset-x-2 top-1/2 flex -translate-y-1/2 justify-between sm:inset-x-3">
              <Button type="button" variant="outline" size="icon" className="pointer-events-auto size-10 shrink-0 rounded-full bg-card/95" aria-label={t("galleryPrevious")} onClick={() => move(-1)}>
                <ChevronLeft aria-hidden="true" className="rtl:rotate-180" />
              </Button>
              <Button type="button" variant="outline" size="icon" className="pointer-events-auto size-10 shrink-0 rounded-full bg-card/95" aria-label={t("galleryNext")} onClick={() => move(1)}>
                <ChevronRight aria-hidden="true" className="rtl:rotate-180" />
              </Button>
            </div>
            <span aria-live="polite" aria-atomic="true" className="sr-only">
              {t("galleryPosition", { number: activeIndex + 1, total: images.length })}
            </span>
          </>
        )}
      </div>

      {images.length > 1 && (
        <fieldset className="min-w-0 md:relative md:col-start-1 md:row-start-1">
          <legend className="sr-only">{t("galleryTitle")}</legend>
          <div ref={thumbnailRail} className="flex min-w-0 gap-2 overflow-x-auto overflow-y-hidden overscroll-contain p-1 md:absolute md:inset-0 md:flex-col md:overflow-x-hidden md:overflow-y-auto">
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
                    ref={activeIndex === index ? activeThumbnail : undefined}
                    htmlFor={id}
                    className="flex size-16 cursor-pointer items-center justify-center overflow-hidden rounded-md border border-border bg-card p-1 hover:border-primary peer-checked:border-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring md:size-14"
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
      <dialog
        ref={dialogRef}
        data-product-photo-dialog=""
        aria-labelledby={group + "-lightbox-title"}
        className="fixed inset-0 m-0 h-dvh max-h-none w-dvw max-w-none overflow-hidden overscroll-none border-0 bg-black p-0 text-white backdrop:bg-black"
        onPointerDownCapture={(event) => {
          const start = swipeStart.current;
          if (event.pointerType === "touch" && start && event.pointerId !== start.pointerId) {
            swipeStart.current = null;
          }
        }}
        onClose={(event) => {
          if (event.currentTarget.open) return;
          swipeStart.current = null;
          setZoomedPhoto(null);
          setLightboxImageId(null);
          triggerRef.current?.focus({ preventScroll: true });
        }}
        onKeyDown={(event) => {
          if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
              images.length < 2 || (event.key !== "ArrowLeft" && event.key !== "ArrowRight")) return;
          if (isZoomed && event.target instanceof Node && photoViewport.current?.contains(event.target)) return;
          event.preventDefault();
          moveLightboxHorizontally(event.key === "ArrowRight" ? 1 : -1, event.currentTarget);
        }}
      >
        <div className="flex h-full min-h-0 flex-col overscroll-contain">
          <header className="flex shrink-0 flex-wrap items-center justify-between gap-x-2 bg-black px-2">
            <h2 id={group + "-lightbox-title"} className="sr-only">
              {t("galleryTitle")}: {title}
            </h2>
            <span dir="ltr" aria-hidden="true" className="px-2 py-1 text-sm tabular-nums text-white/80">
              {lightboxImage ? `${lightboxIndex + 1} / ${images.length}` : ""}
            </span>
            <span role="status" aria-live="polite" aria-atomic="true" className="sr-only">
              {lightboxImage ? t("galleryPosition", { number: lightboxIndex + 1, total: images.length }) : ""}
            </span>
            <div className="ms-auto flex flex-wrap items-center justify-end">
              {lightboxImage && (
                <>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className={`${lightboxTool} aria-pressed:bg-white/25`}
                    aria-label={t("galleryZoom")}
                    aria-pressed={isZoomed}
                    aria-controls={group + "-photo-viewport"}
                    onClick={() => setZoomedPhoto(isZoomed ? null : { id: lightboxImage.id, url: lightboxImage.url })}
                  >
                    <ZoomIn aria-hidden="true" />
                  </Button>
                  {isOriginalImageLink(lightboxImage.url) && (
                    <Button asChild variant="ghost" size="icon" className={lightboxTool}>
                      <a href={lightboxImage.url} target="_blank" rel="noopener noreferrer" aria-label={t("galleryOpenImage")}>
                        <ExternalLink aria-hidden="true" />
                      </a>
                    </Button>
                  )}
                </>
              )}
              <Button
                ref={closeRef}
                type="button"
                variant="ghost"
                size="icon"
                className={lightboxTool}
                aria-label={t("galleryClose")}
                onClick={() => dialogRef.current?.close()}
              >
                <X aria-hidden="true" />
              </Button>
            </div>
          </header>
          {lightboxImage && (
            <div className="relative min-h-0 flex-1">
              <div
                key={JSON.stringify([lightboxImage.id, lightboxImage.url, isZoomed])}
                id={group + "-photo-viewport"}
                ref={setPhotoViewport}
                data-zoomed={isZoomed}
                onPointerDown={canSwipe ? (event) => {
                  if (event.pointerType !== "touch" || !event.isPrimary || event.button !== 0) return;
                  swipeStart.current = { pointerId: event.pointerId, x: event.clientX, y: event.clientY };
                } : undefined}
                onPointerUp={canSwipe ? (event) => {
                  const start = swipeStart.current;
                  if (!start || event.pointerType !== "touch" || !event.isPrimary ||
                      event.pointerId !== start.pointerId) return;
                  swipeStart.current = null;
                  const dx = event.clientX - start.x;
                  const dy = event.clientY - start.y;
                  if (Math.abs(dx) < 48 || Math.abs(dx) <= 1.5 * Math.abs(dy)) return;
                  const dialog = dialogRef.current;
                  if (!dialog?.open) return;
                  moveLightboxHorizontally(dx < 0 ? 1 : -1, dialog);
                } : undefined}
                onPointerCancel={canSwipe ? (event) => {
                  if (swipeStart.current?.pointerId === event.pointerId) swipeStart.current = null;
                } : undefined}
                onLostPointerCapture={canSwipe ? (event) => {
                  if (swipeStart.current?.pointerId === event.pointerId) swipeStart.current = null;
                } : undefined}
                dir="ltr"
                tabIndex={isZoomed ? 0 : undefined}
                role={isZoomed ? "region" : undefined}
                aria-label={isZoomed ? t("galleryZoomViewport") : undefined}
                className={`h-full w-full min-h-0 overscroll-contain ${isZoomed
                  ? "overflow-auto focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-white"
                  : canSwipe ? "overflow-hidden [touch-action:pan-y_pinch-zoom]" : "overflow-hidden"}`}
              >
                <div className={isZoomed ? "h-[200%] w-[200%] p-6 sm:p-10" : "h-full w-full p-3 sm:p-5"}>
                  {/* eslint-disable-next-line @next/next/no-img-element */}
                  <img
                    src={lightboxImage.url}
                    alt={imageAlt(lightboxImage, lightboxIndex)}
                    className="h-full w-full object-contain"
                  />
                </div>
              </div>
              {images.length > 1 && (
                <div className="pointer-events-none absolute inset-x-0 top-1/2 flex -translate-y-1/2 items-center justify-between px-2 sm:px-4">
                  <Button type="button" variant="ghost" size="icon" className={lightboxArrow} aria-label={t("galleryPrevious")} onClick={() => moveLightbox(-1)}>
                    <ChevronLeft aria-hidden="true" className="rtl:rotate-180" />
                  </Button>
                  <Button type="button" variant="ghost" size="icon" className={lightboxArrow} aria-label={t("galleryNext")} onClick={() => moveLightbox(1)}>
                    <ChevronRight aria-hidden="true" className="rtl:rotate-180" />
                  </Button>
                </div>
              )}
            </div>
          )}
        </div>
      </dialog>
    </section>
  );
}

export function ProductDetailView({
  product,
  locale,
  categoryMetadata,
  sameBrand,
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
  const shareVariantId = selectedVariant &&
    product.variants.some((variant) => variant.id === selectedVariant.id)
      ? selectedVariant.id
      : undefined;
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
  const translation = storefrontProductTranslation(product, locale);
  const title = translation?.title || product.handle || t("untitled");
  const hasDescription = Boolean(translation?.description?.trim());
  const hasSpecs = specifications.length > 0;
  const descriptionId = `product-description-${product.id}`;
  const specsId = `product-specifications-${product.id}`;
  const purchaseId = `product-purchase-${product.id}`;
  const vendor = product.vendor?.trim();
  const tagKey = (label: string) => label.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase());
  const tagLinks = new Map<string, string | null>();
  const tagCounts = new Map<string, number>();
  for (const attachment of product.catalogTags ?? []) {
    const id = parseCatalogTagId(attachment?.id);
    const label = typeof attachment?.name === "string" ? tagKey(attachment.name) : "";
    if (id) tagCounts.set(id, (tagCounts.get(id) ?? 0) + 1);
    if (label) tagLinks.set(label, tagLinks.has(label) ? null : id ?? null);
  }
  const tags: { label: string; href: string | null }[] = [];
  const seenTags = new Set<string>();
  for (const ownerTag of product.tags) {
    const label = ownerTag.trim();
    const key = tagKey(label);
    if (!label || seenTags.has(key)) continue;
    seenTags.add(key);
    const id = tagLinks.get(key);
    tags.push({
      label,
      href: id && tagCounts.get(id) === 1
        ? localizedPath(locale, "/products") + "?" + new URLSearchParams({ tag_id: id })
        : null,
    });
  }
  const tagsLabelId = `product-tags-${product.id}`;
  const primaryBrand = admittedPrimaryBrand(product);
  const catalogReturnHref = storefrontCatalogReturnHref(locale, buyerProps.initialSearch);

  return (
    <article className="space-y-6 pb-12">
      {catalogReturnHref.includes("?") && (
        <Link
          href={catalogReturnHref}
          className="inline-flex items-center gap-1.5 rounded text-sm font-medium text-muted-foreground transition hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          <ArrowLeft aria-hidden="true" className="size-4 rtl:rotate-180" />
          {t("backToCatalog")}
        </Link>
      )}

      <div className="grid min-w-0 items-start gap-5 xl:gap-6 xl:has-[>[data-product-same-brand]]:grid-cols-[minmax(0,1fr)_14rem]">
        <div className="grid min-w-0 gap-5 lg:grid-cols-2 lg:grid-rows-[auto_1fr] lg:gap-x-8">
          <header className="min-w-0 space-y-3 lg:col-start-2 lg:row-start-1">
            <h1 className="break-words text-2xl font-medium tracking-tight text-foreground">{title}</h1>
            <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2">
              {primaryBrand && (
                <p className="min-w-0 break-words text-sm font-medium text-muted-foreground">
                  {t("primaryBrandLabel")}{" "}
                  <Link
                    href={localizedPath(locale, "/products") + "?" + new URLSearchParams({ brand_id: primaryBrand.id })}
                    prefetch={false}
                    className="rounded text-foreground underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  ><bdi>{primaryBrand.name}</bdi></Link>
                </p>
              )}
              {vendor && vendor !== primaryBrand?.name && (
                <p className="min-w-0 break-words text-sm font-medium text-muted-foreground">{vendor}</p>
              )}
              {isBundle && (
                <span className="rounded bg-secondary px-2 py-1 text-xs font-medium text-secondary-foreground">
                  {t("bundleBadge")}
                </span>
              )}
              <ProductShareLink
                key={JSON.stringify([buyerProps.path, product.id, shareVariantId])}
                path={buyerProps.path}
                productId={product.id}
                variantId={shareVariantId}
              />
            </div>
          </header>
          <div className="min-w-0 lg:col-start-1 lg:row-span-2 lg:row-start-1">
            <ProductGallery
              key={JSON.stringify([product.id, selectedVariant?.id, preferredImageId])}
              images={product.images ?? []}
              title={title}
              preferredImageId={preferredImageId}
            />
          </div>
          <section aria-labelledby={purchaseId} className="min-w-0 space-y-3 self-start border-t border-border pt-4 lg:col-start-2 lg:row-start-2">
            <h2 id={purchaseId} className="sr-only">{t("purchaseTitle")}</h2>
            <ProductBuyerPanel
              {...buyerProps}
              product={product}
              locale={locale}
              onSelectedVariantChange={onSelectedVariantChange}
            />
            {categoryMetadata}
            {tags.length > 0 && (
              <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-1 text-sm">
                <span id={tagsLabelId} className="text-muted-foreground">{t("tagsLabel")}</span>
                <ul aria-labelledby={tagsLabelId} className="flex min-w-0 list-none flex-wrap gap-x-2 gap-y-1">
                  {tags.map(({ label, href }, index) => (
                    <li key={label} className="min-w-0 [overflow-wrap:anywhere]">
                      {href ? <Link href={href} prefetch={false} className="rounded underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"><bdi>{label}</bdi></Link>
                        : <bdi>{label}</bdi>}{index < tags.length - 1 && <span aria-hidden="true">,</span>}
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </section>
        </div>
        {sameBrand}
      </div>

      {(hasDescription || hasSpecs) && (
        <div className="space-y-6 rounded-xl border border-border bg-card p-4 sm:p-6">
          <ProductDetailSections
            label={t("pageSections")}
            description={hasDescription ? {
              id: descriptionId,
              title: t("description"),
              content: (
                <p className="whitespace-pre-line break-words text-sm leading-7 text-muted-foreground">
                  {translation?.description}
                </p>
              ),
            } : undefined}
            specifications={hasSpecs ? {
              id: specsId,
              title: specificationLabels.title,
              content: (
                <dl className="divide-y divide-border rounded-lg border border-border">
                  {specifications.map((row) => (
                    <div key={row.code} className="grid min-w-0 gap-1 px-4 py-3 text-sm sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)] sm:gap-4">
                      <dt className="break-words font-medium text-foreground">{row.label}</dt>
                      <dd className="break-words text-muted-foreground">{row.value}</dd>
                    </div>
                  ))}
                </dl>
              ),
            } : undefined}
          />
        </div>
      )}
    </article>
  );
}
