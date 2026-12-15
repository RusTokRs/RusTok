/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
"use client";

import {
  useEffect,
  useInsertionEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { usePathname, useSearchParams } from "next/navigation";
import Link from "@/shared/locale/shopper-navigation";
import { useTranslations } from "@rustok/next-fluent";
import {
  pricingContextQuery,
  type StorefrontPricingQuery,
} from "@rustok/pricing-frontend";
import { checkoutCartHref, pricingExpectationFromCart, useCart } from "@rustok/cart-frontend";
import { useStorefrontModuleEnabled } from "@/shared/lib/enabled-modules-context";
import { Button } from "@/shared/ui/base/button";
import { Input, NativeSelect, Label } from "@rustok/ui-controls";
import {
  fetchStorefrontProductPricing,
  type ProductGraphqlExecutor,
} from "../api/products";
import type {
  StorefrontProductDetail,
  StorefrontProductVariant,
  StorefrontProductPricingDetail,
} from "../api/types";
import {
  assertBuyerQuote,
  buildBuyerView,
  buyerAxisViews,
  buyerCurrencies,
  buyerHref,
  buyerHistoryTarget,
  buyerLiveSearch,
  buyerQuoteKey,
  buyerQuantityStep,
  buyerSkuAvailability,
  buyerInputInScope,
  createBuyerInput,
  updateBuyerInput,
  buyerCartRecovery,
  pickBuyerAxis,
  type BuyerErrorCode,
  type BuyerRoute,
  type BuyerReadStatus,
} from "../catalog/buyer";
import { storefrontProductCatalogContext } from "../catalog/pagination";

export interface ProductBuyerPanelProps {
  product: StorefrontProductDetail;
  locale: string;
  tenantSlug?: string | null;
  token?: string | null;
  graphql: ProductGraphqlExecutor;
  path: string;
  /** The same localized Product path rendered without its locale for a trusted shopper request. */
  publicPath?: string;
  initialSearch: string;
  initialRoute: BuyerRoute | null;
  initialError?: BuyerErrorCode | null;
  initialQuote?: StorefrontProductPricingDetail | null;
  localePaths?: Readonly<Record<string, string>>;
  onExplicitCurrencyChange?: (currencyCode: string | null) => void;
  onSelectedVariantChange?: (variant: StorefrontProductVariant | null) => void;
}

export function ProductBuyerPanel(props: ProductBuyerPanelProps) {
  const messages = useTranslations("Product");
  if (!props.initialRoute) {
    const resetQuery = storefrontProductCatalogContext(new URLSearchParams(props.initialSearch));
    resetQuery.set("product_id", props.product.id);
    return (
      <section
        aria-live="polite"
        className="space-y-3 rounded-xl border border-destructive p-4"
      >
        <p role="alert">
          {messages(
            props.initialError === "projection"
              ? "buyerProjectionError"
              : "buyerRequestError",
          )}
        </p>
        <Button asChild variant="outline">
          <a href={`${props.path}?${resetQuery}`}>{messages("buyerReset")}</a>
        </Button>
      </section>
    );
  }
  return (
    <ProductBuyerInteraction {...props} initialRoute={props.initialRoute} />
  );
}

function ProductBuyerInteraction({
  product,
  locale,
  tenantSlug,
  token,
  graphql,
  path,
  publicPath,
  initialSearch,
  initialRoute,
  initialQuote = null,
  localePaths = {},
  onSelectedVariantChange,
  onExplicitCurrencyChange,
}: ProductBuyerPanelProps & { initialRoute: BuyerRoute }) {
  const messages = useTranslations("Product");
  const cartMessages = useTranslations("Cart");
  const cartState = useCart();
  const cartModuleEnabled = useStorefrontModuleEnabled("cart");
  const checkoutModuleEnabled = useStorefrontModuleEnabled("commerce");
  const pathname = usePathname();
  const search = useSearchParams()?.toString();
  const cartCanStartPurchase =
    cartState.enabled &&
    !cartState.isLoading &&
    !cartState.isUpdating &&
    cartState.actionError !== "auth" &&
    cartState.actionError !== "restore" &&
    cartState.actionError !== "unconfirmed";
  const scope = useMemo(
    () => ({ product, locale, tenantSlug }),
    [product, locale, tenantSlug],
  );
  const [storedInput, setInput] = useState(() =>
    createBuyerInput(scope, initialRoute),
  );
  const input = buyerInputInScope(storedInput, scope, initialRoute);
  const { selection, request, quantityText } = input;
  const selectedVariant = selection.status === "selected" ? selection.variant : null;
  const selectedSku = selectedVariant?.sku?.trim();
  useLayoutEffect(() => {
    onSelectedVariantChange?.(selectedVariant);
  }, [onSelectedVariantChange, selectedVariant]);
  const axes = useMemo(
    () => buyerAxisViews(product, selection.values),
    [product, selection.values],
  );
  useEffect(() => {
    setInput((previous) => (previous.scope === scope ? previous : input));
  }, [scope, input]);
  const [retry, setRetry] = useState(0);
  const quantity = useMemo(
    () =>
      buildBuyerView(product, selection, quantityText, request, null, "idle")
        .quantity,
    [product, selection, quantityText, request],
  );
  const decreaseQuantity = buyerQuantityStep(quantityText, -1);
  const increaseQuantity = buyerQuantityStep(quantityText, 1);
  function stepQuantity(direction: -1 | 1) {
    if (cartState.isUpdating) return;
    setInput((previous) => {
      const current = buyerInputInScope(previous, scope, initialRoute);
      const next = buyerQuantityStep(current.quantityText, direction);
      return next === null ? previous : updateBuyerInput(current, { quantityText: next });
    });
  }
  const availability = buyerSkuAvailability(selectedVariant, quantity);
  const query = useMemo<StorefrontPricingQuery>(
    () => ({ ...request, quantity: quantity ?? undefined }),
    [request, quantity],
  );
  const readKey = JSON.stringify([
    buyerQuoteKey(product.id, selection.variant?.id ?? null, query),
    input.revision,
  ]);
  const confirmationScope = useMemo(
    () => ({ scope, path, publicPath, readKey, retry }),
    [scope, path, publicPath, readKey, retry],
  );
  const liveConfirmation = useRef<typeof confirmationScope | null>(null);
  // Track committed Product input, not speculative renders. Cart enablement and
  // actor changes have their own fence in CartProvider.
  useInsertionEffect(() => {
    liveConfirmation.current = confirmationScope;
    return () => {
      if (liveConfirmation.current === confirmationScope)
        liveConfirmation.current = null;
    };
  }, [confirmationScope]);
  // Cart capability, restore, projection or refusal changes create a new quote scope without
  // erasing the user's selected tuple or quantity. Only product/route scope resets the input.
  const quoteScope = useMemo(
    () => ({
      scope,
      token,
      graphql,
      cart: cartState.cart,
      enabled: cartState.enabled,
      loading: cartState.isLoading,
      error: cartState.actionError,
    }),
    [
      scope,
      token,
      graphql,
      cartState.cart,
      cartState.enabled,
      cartState.isLoading,
      cartState.actionError,
    ],
  );
  const [added, setAdded] = useState<{
    confirmation: typeof confirmationScope;
    owner: object;
    cartId: string;
    variantId: string;
  } | null>(null);
  // A successful write itself changes the cart snapshot used to scope quotes.
  // Keep the receipt against the stable buyer and Cart owner, not that old snapshot.
  const addConfirmed = !!added
    && added.confirmation === confirmationScope
    && added.owner === cartState.checkoutIdentity
    && cartState.enabled
    && !cartState.isLoading
    && !cartState.isUpdating
    && !cartState.actionError
    && cartState.cart?.id === added.cartId
    && cartState.cart.lineItems.some((line) => line.variantId === added.variantId);
  const confirmedCheckoutHref =
    addConfirmed && cartModuleEnabled && checkoutModuleEnabled && cartState.cart
      ? checkoutCartHref(locale, cartState.cart)
      : null;
  const [read, setRead] = useState<{
    scope: typeof quoteScope;
    key: string;
    retry: number;
    data: StorefrontProductPricingDetail | null;
    status: BuyerReadStatus;
  }>({
    scope: quoteScope,
    key: readKey,
    retry,
    data: initialQuote,
    status: initialQuote ? "ready" : "idle",
  });
  const visible =
    read.scope === quoteScope && read.key === readKey && read.retry === retry;
  const data =
    visible && quantity !== null && selection.status === "selected"
      ? read.data
      : null;
  const seed = useRef({ scope: quoteScope, key: readKey, used: false });
  const status = visible ? read.status : "pending";
  const view = buildBuyerView(
    product,
    selection,
    quantityText,
    query,
    data,
    status,
  );
  // Only synchronize Cart's reference once its provider has resolved it. Preserve
  // the URL on disabled, pending or refused restore rather than repairing it here.
  const cartReference =
    cartState.enabled &&
    !cartState.isLoading &&
    cartState.actionError !== "auth" &&
    cartState.actionError !== "restore" &&
    cartState.actionError !== "unconfirmed"
      ? cartState.reference
      : undefined;
  const linkDraft = useMemo(
    () => ({ selection, query, quantityText, cartReference }),
    [selection, query, quantityText, cartReference],
  );
  const lastSearch = useRef(initialSearch);
  const [savedLink, setSavedLink] = useState<{
    scope: typeof scope;
    draft: typeof linkDraft;
    location: { href: string; search: string; hash: string } | null;
  } | null>(null);
  const currentLink = savedLink?.scope === scope && savedLink.draft === linkDraft
    ? savedLink
    : null;
  const linkReady = currentLink?.location != null;
  const linkFailed = currentLink?.location === null;
  const cartExpectation =
    cartState.cart && view.quantity !== null
      ? pricingExpectationFromCart(cartState.cart, view.quantity)
      : null;
  const cartRecovery = cartExpectation
    ? buyerCartRecovery(cartExpectation.locale, locale, localePaths)
    : null;
  const recoveryHref =
    cartExpectation && cartRecovery?.kind === "navigate" && currentLink?.location
      ? buyerHref(
          cartRecovery.path,
          currentLink.location.search,
          product.id,
          selection,
          pricingContextQuery(cartExpectation),
          quantityText,
        ) + currentLink.location.hash
      : null;
  const currencies = buyerCurrencies(product);

  useEffect(() => {
    function save() {
      // The router hooks wake this effect on navigation; window.location is
      // authoritative here because their values may lag native history writes.
      const location = window.location;
      const target = buyerHistoryTarget(
        path,
        lastSearch.current,
        location,
        product.id,
        linkDraft,
        publicPath,
      );
      try {
        if (target && target.search !== location.search)
          window.history.replaceState(null, "", target.href);
        if (target) lastSearch.current = target.search;
        setSavedLink({ scope, draft: linkDraft, location: target });
      } catch {
        setSavedLink({ scope, draft: linkDraft, location: null });
      }
    }
    save();
    window.addEventListener("hashchange", save);
    return () => window.removeEventListener("hashchange", save);
  }, [scope, path, publicPath, product.id, linkDraft, pathname, search]);

  useEffect(() => {
    if (
      !query.currencyCode ||
      quantity === null ||
      selection.status !== "selected"
    ) {
      setRead({
        scope: quoteScope,
        key: readKey,
        retry,
        data: null,
        status: "idle",
      });
      return;
    }
    if (
      !seed.current.used &&
      input.revision === 0 &&
      retry === 0 &&
      seed.current.scope === quoteScope &&
      seed.current.key === readKey &&
      initialQuote
    ) {
      seed.current.used = true;
      return;
    }
    seed.current.used = true;
    let cancelled = false;
    setRead({
      scope: quoteScope,
      key: readKey,
      retry,
      data: null,
      status: "pending",
    });
    void fetchStorefrontProductPricing(
      graphql,
      product.id,
      locale,
      {
        currencyCode: query.currencyCode,
        regionId: query.regionId ?? undefined,
        priceListId: query.priceListId ?? undefined,
        channelId: query.channelId ?? undefined,
        channelSlug: query.channelSlug ?? undefined,
        quantity,
      },
      tenantSlug,
      token,
    )
      .then((quote) => {
        if (!quote) throw new Error("Pricing observation is missing");
        assertBuyerQuote(product, quote, query);
        if (!cancelled)
          setRead({
            scope: quoteScope,
            key: readKey,
            retry,
            data: quote,
            status: "ready",
          });
      })
      .catch(() => {
        if (!cancelled)
          setRead({
            scope: quoteScope,
            key: readKey,
            retry,
            data: null,
            status: "failed",
          });
      });
    return () => {
      cancelled = true;
    };
    // The immutable key includes every price selector, SKU and quantity. `scope` includes
    // product projection, tenant, actor, locale and executor; obsolete responses cannot publish.
  }, [
    quoteScope,
    readKey,
    retry,
    input.revision,
    query,
    quantity,
    selection.status,
    graphql,
    locale,
    tenantSlug,
    token,
    product,
    initialQuote,
  ]);

  async function add() {
    if (
      !currentLink?.location ||
      !cartCanStartPurchase ||
      !view.canPurchase ||
      !selection.variant ||
      view.quantity === null ||
      !data?.resolutionContext
    )
      return;
    setAdded(null);
    const approvedSearch = currentLink.location.search;
    let routeRefused = false;
    const isSelectionCurrent = () => {
      if (liveConfirmation.current !== confirmationScope) return false;
      routeRefused = !buyerLiveSearch(path, approvedSearch, window.location, publicPath);
      return !routeRefused;
    };
    const accepted = await cartState.addItem(
      selection.variant.id,
      view.quantity,
      { ...data.resolutionContext, locale },
      product.id,
      isSelectionCurrent,
    );
    if (liveConfirmation.current !== confirmationScope) return;
    if (routeRefused) {
      setSavedLink((previous) =>
        previous === currentLink ? { ...currentLink, location: null } : previous,
      );
      return;
    }
    if (accepted) {
      setAdded({
        confirmation: confirmationScope,
        owner: cartState.checkoutIdentity,
        cartId: accepted.id,
        variantId: selection.variant.id,
      });
      cartState.openCart();
    }
  }

  const availabilityMessages = {
    inStock: "availabilityInStock",
    toOrder: "availabilityToOrder",
    outOfStock: "availabilityOutOfStock",
    quantityUnavailable: "availabilityQuantityUnavailable",
  } as const;
  const statuses = {
    invalidQuantity: "buyerInvalidQuantity",
    chooseAxes: "buyerChooseAxes",
    missingTuple: "buyerMissingTuple",
    chooseCurrency: "buyerChooseCurrency",
    loading: "buyerLoading",
    unavailable: "pricingUnavailable",
    unpriced: "pricingUnpriced",
    preview: "buyerPreview",
    stock: "buyerStock",
    ready: "buyerReady",
  } as const;
  const errors = {
    auth: "buyerAuthRefused",
    restore: "buyerCartRestore",
    context: "buyerCartContext",
    invalid: "buyerRequestError",
    unconfirmed: "buyerCartUnconfirmed",
  } as const;

  return (
    <section className="space-y-5">
      <div aria-live="polite" aria-atomic="true" aria-busy={status === "pending"} className="space-y-2">
        {view.price && (
          <div className="flex flex-wrap items-baseline gap-3">
            <p className="text-3xl font-bold tabular-nums text-foreground">
              {view.price.amount} {view.price.currencyCode}
            </p>
            {view.price.onSale && view.price.compareAtAmount && (
              <del className="text-base tabular-nums text-muted-foreground">
                {view.price.compareAtAmount} {view.price.currencyCode}
              </del>
            )}
          </div>
        )}
        <p id="product-buyer-status" className="text-sm text-muted-foreground">
          {messages(statuses[view.status])}
        </p>
        {data?.resolvedAt && view.price && (
          <p className="text-xs text-muted-foreground">
            {messages("buyerObservation")}{" "}
            <time dateTime={data.resolvedAt}>{data.resolvedAt}</time>
          </p>
        )}
      </div>
      {axes.map((axis) => {
        const chooseAxisValue = (value: string) =>
          setInput(
            updateBuyerInput(input, {
              selection: pickBuyerAxis(product, selection.values, axis.attributeId, value),
            }),
          );

        if (axis.options.length > 12) {
          return (
            <div key={axis.attributeId} className="space-y-2">
              <Label
                htmlFor={`axis-${axis.attributeId}`}
                className="text-sm font-medium"
              >
                {axis.name}
              </Label>
              <NativeSelect
                id={`axis-${axis.attributeId}`}
                name={`axis.${axis.attributeId}`}
                value={selection.values[axis.attributeId] ?? ""}
                disabled={cartState.isUpdating}
                onChange={(event) => chooseAxisValue(event.target.value)}
              >
                <option value="">{messages("buyerNotSelected")}</option>
                {axis.options.map((value) => (
                  <option
                    key={value.optionId}
                    value={value.optionId}
                    disabled={value.disabled}
                  >
                    {value.value}
                  </option>
                ))}
              </NativeSelect>
            </div>
          );
        }

        const currentValue = selection.values[axis.attributeId] ?? "";
        const choices = [
          {
            optionId: "",
            value: messages("buyerNotSelected"),
            disabled: false,
            thumbnailUrl: null,
          },
          ...axis.options,
        ];
        return (
          <fieldset key={axis.attributeId} disabled={cartState.isUpdating} className="min-w-0">
            <legend className="mb-2 text-sm font-medium">{axis.name}</legend>
            <div className="flex flex-wrap gap-2">
              {choices.map((choice) => {
                const id = `axis-${axis.attributeId}-${choice.optionId || "clear"}`;
                return (
                  <div key={choice.optionId} className="min-w-0">
                    <input
                      id={id}
                      className="peer sr-only"
                      name={`axis.${axis.attributeId}`}
                      type="radio"
                      value={choice.optionId}
                      checked={currentValue === choice.optionId}
                      disabled={choice.disabled}
                      onChange={() => chooseAxisValue(choice.optionId)}
                    />
                    <Label
                      htmlFor={id}
                      className="inline-flex min-h-9 max-w-full cursor-pointer items-center gap-2 break-words rounded-md border border-border px-3 py-1.5 hover:border-primary peer-checked:border-primary peer-checked:bg-primary/10 peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-disabled:cursor-not-allowed peer-disabled:opacity-50"
                    >
                      {choice.thumbnailUrl && (
                        // Product owns and resolves this attachment URL, including tenant CDNs.
                        // eslint-disable-next-line @next/next/no-img-element
                        <img
                          src={choice.thumbnailUrl}
                          alt=""
                          loading="lazy"
                          width={32}
                          height={32}
                          className="size-8 shrink-0 rounded object-contain"
                        />
                      )}
                      <span className="min-w-0 break-words">{choice.value}</span>
                    </Label>
                  </div>
                );
              })}
            </div>
          </fieldset>
        );
      })}
      <div className={availability ? "flex flex-wrap items-center gap-x-3 gap-y-2" : "sr-only"}>
        <div role="status" aria-atomic="true">
          {availability && (
            <span className={"inline-flex max-w-full rounded-full px-2.5 py-1 text-xs font-medium " +
              (availability === "inStock" ? "bg-primary/10 text-primary" :
                availability === "toOrder" ? "bg-secondary text-secondary-foreground" :
                  "bg-destructive/10 text-destructive")}>
              {messages(availabilityMessages[availability])}
            </span>
          )}
        </div>
      </div>
      <div className="max-w-52">
        <div className="space-y-2">
          <Label
            htmlFor="product-buyer-currency"
            className="text-sm font-medium"
          >
            {messages("buyerCurrency")}
          </Label>
          <NativeSelect
            id="product-buyer-currency"
            value={request.currencyCode ?? ""}
            disabled={cartState.isUpdating}
            onChange={(event) => {
              const currencyCode = event.target.value || undefined;
              onExplicitCurrencyChange?.(currencyCode ?? null);
              setInput(
                updateBuyerInput(input, {
                  request: {
                    ...request,
                    currencyCode,
                    regionId: null,
                    priceListId: null,
                  },
                }),
              );
            }}
          >
            <option value="">{messages("buyerNotSelected")}</option>
            {[
              ...new Set([
                ...currencies,
                ...(request.currencyCode ? [request.currencyCode] : []),
              ]),
            ]
              .sort()
              .map((currency) => (
                <option key={currency}>{currency}</option>
              ))}
          </NativeSelect>
        </div>
      </div>
      {linkFailed && <p role="alert">{messages("buyerLinkError")}</p>}
      {!cartState.enabled && (
        <p role="status">{cartMessages("disabledError")}</p>
      )}
      {cartState.actionError && (
        <div
          role="alert"
          className="space-y-2 rounded-lg border border-destructive p-3 text-sm"
        >
          <p>{messages(errors[cartState.actionError])}</p>
          <Button
            variant="outline"
            onClick={() => {
              cartState.openCart();
              void cartState.refreshCart();
            }}
          >
            {messages("buyerInspectCart")}
          </Button>
          {(cartState.actionError === "restore" ||
            cartState.actionError === "unconfirmed") && (
            <Button variant="outline" onClick={cartState.clearCart}>
              {messages("buyerResetCartReference")}
            </Button>
          )}
        </div>
      )}
      <div className="flex flex-col items-start gap-3 border-t border-border pt-4 sm:flex-row sm:flex-wrap sm:items-end">
        <div className="min-w-0 max-w-full space-y-2">
          <Label
            htmlFor="product-buyer-quantity"
            className="text-sm font-medium"
          >
            {messages("quantity")}
          </Label>
          <div className="grid min-w-0 max-w-52 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-1">
            <Button
              type="button"
              variant="outline"
              size="icon"
              className="size-11 text-lg"
              aria-label={messages("quantityDecrease")}
              aria-controls="product-buyer-quantity"
              disabled={cartState.isUpdating || decreaseQuantity === null}
              onClick={() => stepQuantity(-1)}
            >
              <span aria-hidden="true">−</span>
            </Button>
            <Input
              id="product-buyer-quantity"
              type="text"
              inputMode="numeric"
              value={quantityText}
              disabled={cartState.isUpdating}
              onChange={(event) => {
                const quantityText = event.currentTarget.value;
                setInput((previous) =>
                  updateBuyerInput(buyerInputInScope(previous, scope, initialRoute), { quantityText }),
                );
              }}
              aria-invalid={view.quantity === null}
              aria-describedby="product-buyer-status"
              className="h-11 text-center tabular-nums"
            />
            <Button
              type="button"
              variant="outline"
              size="icon"
              className="size-11 text-lg"
              aria-label={messages("quantityIncrease")}
              aria-controls="product-buyer-quantity"
              disabled={cartState.isUpdating || increaseQuantity === null}
              onClick={() => stepQuantity(1)}
            >
              <span aria-hidden="true">+</span>
            </Button>
          </div>
        </div>
        <Button
          className="min-h-11 px-6"
          onClick={() => void add()}
          disabled={!linkReady || !cartCanStartPurchase || !view.canPurchase}
        >
          {cartState.isUpdating ? messages("buyerAdding") : messages("addToCart")}
        </Button>
      </div>
      {addConfirmed && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-muted/40 p-3">
          <p role="status" className="text-sm font-medium text-foreground">{messages("addedToCart")}</p>
          <Button variant="outline" aria-haspopup="dialog" onClick={cartState.openCart}>
            {cartMessages("open")}
          </Button>
          {confirmedCheckoutHref && (
            <Button asChild>
              <Link href={confirmedCheckoutHref} prefetch={false}>
                {cartMessages("proceedToCheckout")}
              </Link>
            </Button>
          )}
        </div>
      )}
      {selectedSku && (
        <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">
          {messages("sku")}:{" "}
          <bdi className="font-mono text-foreground">{selectedSku}</bdi>
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2 empty:hidden">
        {view.status === "unavailable" && (
          <Button
            variant="outline"
            onClick={() => setRetry((value) => value + 1)}
          >
            {messages("buyerRetry")}
          </Button>
        )}
        {cartExpectation && cartRecovery?.kind === "inline" && (
          <Button
            variant="outline"
            disabled={cartState.isUpdating}
            onClick={() =>
              setInput(
                updateBuyerInput(input, {
                  request: {
                    ...pricingContextQuery(cartExpectation),
                    locale: cartExpectation.locale,
                  },
                }),
              )
            }
          >
            {messages("buyerUseCartContext")}
          </Button>
        )}
        {recoveryHref && (
          <Button asChild variant="outline">
            <a href={recoveryHref}>{messages("buyerUseCartContext")}</a>
          </Button>
        )}
        {cartRecovery?.kind === "unavailable" && (
          <p role="status">{messages("buyerCartLocale")}</p>
        )}
        {view.status === "preview" && (
          <Button
            variant="outline"
            onClick={() =>
              setInput(
                updateBuyerInput(input, {
                  request: { ...request, priceListId: null },
                }),
              )
            }
          >
            {messages("buyerOrdinaryQuote")}
          </Button>
        )}
        {currentLink?.location && (
          <Button asChild variant="outline">
            <a href={currentLink.location.href}>{messages("buyerSelectionLink")}</a>
          </Button>
        )}
      </div>
    </section>
  );
}
