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

import { useRef, useState } from "react";
import Link from "@/shared/locale/shopper-navigation";
import { useTranslations } from "@rustok/next-fluent";
import { CheckoutReceipt } from "@rustok/order-frontend";
import { useStorefrontModuleEnabled } from "@/shared/lib/enabled-modules-context";
import {
  AlertCircle,
  ArrowLeft,
  Loader2,
  Package,
} from "lucide-react";
import type {
  CompleteCheckoutResult,
  CompleteStorefrontCheckoutInput,
  CustomerShippingAddress,
} from "../api/types";
import { useCart } from "../context/cart-context";
import {
  checkoutCartReferenceMatches,
  checkoutDeliveryGroupKey,
  checkoutDeliveryGroupsAddressable,
  checkoutShippingSelections,
  confirmedCheckoutShippingOption,
  normalizeDeliveryCountry,
} from "../core";

function hasPositiveAmount(value: string): boolean {
  return /^\d+(?:\.\d+)?$/.test(value) && /[1-9]/.test(value);
}

export interface CheckoutViewProps {
  locale?: string;
  tenantSlug?: string | null;
  expectedCartReference?: string | string[];
}

export function CheckoutView({
  locale = "ru",
  expectedCartReference,
}: CheckoutViewProps) {
  const isRu = locale.toLowerCase().startsWith("ru");
  const messages = useTranslations("Cart");
  const checkoutText = useTranslations("Checkout");
  const orderEnabled = useStorefrontModuleEnabled("order");
  const productEnabled = useStorefrontModuleEnabled("product");
  const paymentEnabled = useStorefrontModuleEnabled("payment");
  const { enabled, cart, isLoading, isUpdating, actionError, openCart, checkoutIdentity, completeCheckout, selectShippingOption, changeDeliveryCountry } = useCart();
  const uncertain = !enabled || actionError === "auth" || actionError === "restore" || actionError === "unconfirmed";
  const cartReferenceMatches = checkoutCartReferenceMatches(expectedCartReference, cart?.id);
  const continueHref = productEnabled ? `/${encodeURIComponent(locale)}/products` : `/${encodeURIComponent(locale)}`;

  const initialFormData = (): Omit<CustomerShippingAddress, "countryCode"> => ({
    fullName: "",
    email: cart?.email || "",
    phone: "",
    city: "",
    streetAddress: "",
    postalCode: "",
    notes: "",
  });
  const [formData, setFormData] = useState(initialFormData);
  const [countryDraft, setCountryDraft] = useState<string | null>(null);
  const [formIdentity, setFormIdentity] = useState(checkoutIdentity);

  const [isSubmitting, setIsSubmitting] = useState(false);
  const submitting = useRef(false);
  const [unconfirmedInput, setUnconfirmedInput] = useState<CompleteStorefrontCheckoutInput | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [completedOrder, setCompletedOrder] =
    useState<CompleteCheckoutResult | null>(null);

  // A Checkout view can survive an Auth change without unmounting.
  if (formIdentity !== checkoutIdentity) {
    setFormIdentity(checkoutIdentity);
    setFormData(initialFormData());
    setCountryDraft(null);
    setUnconfirmedInput(null);
    setCompletedOrder(null);
    setErrorMessage(null);
  }

  const deliveryGroups = cart?.deliveryGroups;
  const requiresShipping = deliveryGroups === undefined || deliveryGroups.length > 0;
  const groupsAddressable = !!deliveryGroups && checkoutDeliveryGroupsAddressable(deliveryGroups);
  const shippingSelections = deliveryGroups ? checkoutShippingSelections(deliveryGroups) : null;
  const countryInput = countryDraft ?? cart?.countryCode ?? "";
  const countryCode = normalizeDeliveryCountry(countryInput);
  const confirmedCountryCode = normalizeDeliveryCountry(cart?.countryCode ?? "");
  const countryMatches = !requiresShipping || (countryCode !== null && countryCode === confirmedCountryCode);
  const deliveryReady = countryMatches && !!deliveryGroups &&
    shippingSelections !== null && shippingSelections.length === deliveryGroups.length;
  const currencyCode = cart?.currencyCode ?? "";
  const deliveryError = !countryMatches ? checkoutText("deliveryCountryApplyHint")
    : deliveryGroups && !groupsAddressable ? checkoutText("deliveryGroupsUnavailable")
    : deliveryGroups === undefined
      ? (isRu ? "Не удалось подтвердить варианты доставки." : "Delivery options could not be confirmed.")
      : (isRu ? "Выберите подтверждённый способ доставки для каждой группы." : "Choose a confirmed shipping method for each delivery group.");

  const applyCountry = async () => {
    if (!countryCode || countryMatches || !cartReferenceMatches || uncertain || isLoading ||
        isUpdating || submitting.current || unconfirmedInput) return;
    setErrorMessage(null);
    if (!(await changeDeliveryCountry(countryCode))) {
      setErrorMessage(checkoutText("deliveryCountryUnconfirmed"));
    }
  };

  const handleInputChange = (
    e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>,
  ) => {
    const { name, value } = e.target;
    setFormData((prev) => ({ ...prev, [name]: value }));
  };

  const handleShippingOptionChange = async (groupKey: string, optionId: string) => {
    if (!cartReferenceMatches || uncertain || isLoading || isUpdating || !deliveryGroups || !countryMatches ||
        submitting.current || unconfirmedInput) return;
    const selections = checkoutShippingSelections(deliveryGroups, { groupKey, optionId });
    if (!selections) return;
    // Full replacement: keep only currently available, confirmed selections in other groups.
    if (!(await selectShippingOption(undefined, selections))) {
      setErrorMessage(deliveryError);
    } else {
      setErrorMessage(null);
    }
  };

  const handleSubmitOrder = async (e: React.FormEvent) => {
    e.preventDefault();
    if (submitting.current) return;
    // A stale or currently mutating Cart observation is not a checkout authorization.
    if (uncertain || isLoading || isUpdating) {
      setErrorMessage(messages("stateUnknown"));
      return;
    }
    if (!cartReferenceMatches) {
      setErrorMessage(checkoutText("cartReferenceMismatch"));
      return;
    }
    if (!cart?.id || !cart.lineItems || cart.lineItems.length === 0) {
      setErrorMessage(
        isRu
          ? "Корзина пуста. Невозможно оформить заказ."
          : "Cart is empty. Cannot complete checkout.",
      );
      return;
    }

    if (unconfirmedInput && unconfirmedInput.cartId !== cart.id) {
      setErrorMessage(isRu ? "Корзина изменилась. Проверьте статус предыдущего заказа." : "The cart changed. Check the status of your previous order.");
      return;
    }
    if (!deliveryReady && !unconfirmedInput) {
      setErrorMessage(deliveryError);
      return;
    }

    // Validation
    if (!formData.fullName.trim()) {
      setErrorMessage(
        isRu ? "Пожалуйста, введите ваше имя" : "Please enter your full name",
      );
      return;
    }
    if (!formData.email.trim() || !formData.email.includes("@")) {
      setErrorMessage(
        isRu
          ? "Пожалуйста, укажите корректный email"
          : "Please enter a valid email address",
      );
      return;
    }
    if (!formData.phone.trim()) {
      setErrorMessage(
        isRu
          ? "Пожалуйста, введите контактный телефон"
          : "Please enter your phone number",
      );
      return;
    }
    if (requiresShipping && (!formData.city.trim() || !formData.streetAddress.trim())) {
      setErrorMessage(
        isRu
          ? "Пожалуйста, заполните адрес доставки"
          : "Please fill in your delivery address",
      );
      return;
    }

    submitting.current = true;
    setIsSubmitting(true);
    setErrorMessage(null);

    try {
      // Build checkout metadata containing shipping & customer details
      const checkoutMetadata = JSON.stringify({
        customer: {
          fullName: formData.fullName.trim(),
          email: formData.email.trim(),
          phone: formData.phone.trim(),
        },
        shippingAddress: requiresShipping ? {
          countryCode: confirmedCountryCode ?? undefined,
          city: formData.city.trim(),
          streetAddress: formData.streetAddress.trim(),
          postalCode: formData.postalCode.trim(),
        } : undefined,
        notes: formData.notes?.trim() || null,
      });

      const input = unconfirmedInput ?? {
        cartId: cart.id,
        shippingSelections: shippingSelections?.length ? shippingSelections : undefined,
        countryCode: confirmedCountryCode ?? undefined,
        locale,
        createFulfillment: true,
        metadata: checkoutMetadata,
      };
      const response = await completeCheckout(input);

      if (response.status === "confirmed") {
        const result = response.result;
        setUnconfirmedInput(null);
        setCompletedOrder(result);
        try {
          if (typeof window !== "undefined") {
            const raw = localStorage.getItem("rustok_customer_recent_orders");
            const current = raw ? JSON.parse(raw) : [];
            const list = Array.isArray(current) ? current : [];
            const updated = [result.order.id, ...list.filter((id) => id !== result.order.id)].slice(0, 25);
            localStorage.setItem("rustok_customer_recent_orders", JSON.stringify(updated));
          }
        } catch {
          // ignore localStorage error
        }
      } else if (response.status === "unconfirmed") {
        setUnconfirmedInput(input);
        setErrorMessage(isRu
          ? "Сервер не подтвердил результат. Проверьте заказы или повторите ту же отправку без изменения данных."
          : "The outcome is unconfirmed. Check your orders or retry this same submission without editing it.");
      } else if (response.status === "different_request") {
        setErrorMessage(isRu
          ? "Для этой корзины уже есть отправка с другими данными. Сначала проверьте статус заказа."
          : "This cart already has a submission with different details. Check its order status first.");
      } else {
        setErrorMessage(messages("stateUnknown"));
      }
    } finally {
      submitting.current = false;
      setIsSubmitting(false);
    }
  };

  // A completed Order response confirms creation, not a payment capture or email delivery.
  if (completedOrder) {
    const { order, paymentCollection } = completedOrder;
    const paymentKey = (() => {
      switch (paymentCollection?.status) {
        case "pending": return "receiptPaymentPending";
        case "authorized": return "receiptPaymentAuthorized";
        case "captured": return "receiptPaymentCaptured";
        case "cancelled": return "receiptPaymentCancelled";
        default: return "receiptPaymentUnknown";
      }
    })();
    const links = [
      ...(orderEnabled ? [{ href: `/${locale}/orders/${encodeURIComponent(order.id)}`, label: checkoutText("receiptTrack") }] : []),
      ...(productEnabled ? [{ href: `/${locale}/products`, label: messages("continueShopping") }] : []),
      { href: `/${locale}`, label: checkoutText("receiptHome") },
    ];
    return <CheckoutReceipt
      order={order}
      paymentStatus={paymentEnabled ? checkoutText(paymentKey) : undefined}
      labels={{
        title: checkoutText("receiptTitle"),
        orderId: checkoutText("receiptOrderId"),
        orderStatus: checkoutText("receiptOrderStatus"),
        total: checkoutText("receiptTotal"),
        paymentStatus: checkoutText("receiptPaymentStatus"),
      }}
      links={links}
    />;
  }

  // 2. A failed restore or unconfirmed mutation is not an empty/checkout-ready cart.
  if (uncertain) {
    return (
      <div className="mx-auto max-w-4xl space-y-4 px-4 py-24 text-center">
        <p role="alert">
          {messages(!enabled ? "disabledError" : actionError === "auth" ? "authError" :
            actionError === "restore" ? "restoreError" : "unconfirmedError")}
        </p>
        {enabled && (
          <button type="button" onClick={openCart} className="rounded-lg border border-border px-4 py-2">
            {messages("inspect")}
          </button>
        )}
      </div>
    );
  }

  // 3. Loading state, including a Cart mutation whose result has not arrived yet.
  if (isLoading || (isUpdating && !isSubmitting)) {
    return (
      <div className="mx-auto max-w-4xl px-4 py-24 text-center">
        <Loader2 className="mx-auto h-8 w-8 animate-spin text-primary" />
        <p className="mt-4 text-sm text-muted-foreground">
          {isRu ? "Загрузка информации о заказе..." : "Loading checkout details..."}
        </p>
      </div>
    );
  }

  if (!cartReferenceMatches) {
    return (
      <div className="mx-auto max-w-4xl space-y-4 px-4 py-24 text-center">
        <p role="alert">{checkoutText("cartReferenceMismatch")}</p>
        <button type="button" onClick={openCart} className="rounded-lg border border-border px-4 py-2">
          {messages("open")}
        </button>
      </div>
    );
  }

  // 4. Empty cart view
  if (!cart || !cart.lineItems || cart.lineItems.length === 0) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-16 text-center">
        <div className="rounded-3xl border border-dashed border-border bg-card p-12">
          <div className="mx-auto mb-4 flex h-14 w-14 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
            <Package className="h-7 w-7" />
          </div>
          <h2 className="text-2xl font-bold text-foreground">
            {isRu ? "Ваша корзина пуста" : "Your cart is empty"}
          </h2>
          <p className="mx-auto mt-2 max-w-md text-sm text-muted-foreground">
            {isRu
              ? "Добавьте товары или готовые комплекты в корзину перед тем, как перейти к оформлению заказа."
              : "Add products or bundles to your cart before proceeding to checkout."}
          </p>
          <div className="mt-6">
            <Link
              href={continueHref}
              className="inline-flex h-11 items-center justify-center gap-2 rounded-xl bg-primary px-6 text-sm font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs"
            >
              <ArrowLeft className="h-4 w-4" />
              {productEnabled ? checkoutText("backToCatalog") : checkoutText("backToHome")}
            </Link>
          </div>
        </div>
      </div>
    );
  }

  // 5. Main Checkout Form
  return (
    <div className="mx-auto max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
      {/* Top Navigation & Title */}
      <div className="mb-8 flex flex-wrap items-center justify-between gap-4 border-b border-border pb-5">
        <div>
          <Link
            href={continueHref}
            className="inline-flex items-center gap-1.5 text-xs font-semibold text-muted-foreground hover:text-foreground transition"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            {productEnabled ? checkoutText("backToCatalog") : checkoutText("backToHome")}
          </Link>
          <h1 className="mt-2 text-2xl font-extrabold tracking-tight text-foreground sm:text-3xl">
            {isRu ? "Оформление заказа" : "Checkout"}
          </h1>
        </div>


      </div>

      {errorMessage && (
        <div className="mb-6 flex items-start gap-3 rounded-2xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
          <AlertCircle className="h-5 w-5 shrink-0 mt-0.5" />
          <div>
            <span className="font-semibold block">
              {isRu ? "Внимание" : "Checkout error"}
            </span>
            <span>{errorMessage}</span>
          </div>
        </div>
      )}

      <form onSubmit={handleSubmitOrder} className="grid grid-cols-1 gap-8 lg:grid-cols-12">
        {/* Left Column: Checkout Inputs (8 cols) */}
        <fieldset disabled={isSubmitting || unconfirmedInput !== null} className="space-y-8 lg:col-span-7 xl:col-span-8">
          {/* Section 1: Contact Information */}
          <div className="rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs">
            <div className="flex items-center gap-3 border-b border-border/60 pb-4">
              <span className="flex h-7 w-7 items-center justify-center rounded-full bg-primary/10 text-xs font-bold text-primary">
                1
              </span>
              <h2 className="text-lg font-bold text-foreground">
                {isRu ? "Контактные данные" : "Contact Information"}
              </h2>
            </div>

            <div className="mt-6 grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div className="sm:col-span-2">
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Имя и фамилия" : "Full Name"}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <input
                  type="text"
                  name="fullName"
                  autoComplete="name"
                  maxLength={120}
                  required
                  placeholder={isRu ? "Иван Иванов" : "John Doe"}
                  value={formData.fullName}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Электронная почта" : "Email Address"}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <input
                  type="email"
                  name="email"
                  autoComplete="email"
                  maxLength={254}
                  required
                  placeholder="name@example.com"
                  value={formData.email}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Номер телефона" : "Phone Number"}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <input
                  type="tel"
                  name="phone"
                  autoComplete="tel"
                  maxLength={64}
                  required
                  placeholder="+7 (999) 000-00-00"
                  value={formData.phone}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>
            </div>
          </div>

          {/* Section 2: Delivery Address */}
          {requiresShipping && <div className="rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs">
            <div className="flex items-center gap-3 border-b border-border/60 pb-4">
              <span className="flex h-7 w-7 items-center justify-center rounded-full bg-primary/10 text-xs font-bold text-primary">
                2
              </span>
              <h2 className="text-lg font-bold text-foreground">
                {isRu ? "Адрес доставки" : "Delivery Address"}
              </h2>
            </div>

            <div className="mt-6 grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div>
                <label htmlFor="checkout-delivery-country" className="mb-1.5 block text-xs font-semibold text-foreground">
                  {checkoutText("deliveryCountryCode")}
                </label>
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    id="checkout-delivery-country"
                    name="countryCode"
                    autoComplete="country"
                    autoCapitalize="characters"
                    maxLength={2}
                    value={countryInput}
                    onChange={(event) => setCountryDraft(event.target.value)}
                    aria-describedby="checkout-delivery-country-hint"
                    className="min-w-16 w-20 rounded-xl border border-input bg-background px-3 py-2 text-sm text-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                  />
                  <button type="button" onClick={() => void applyCountry()}
                    disabled={!countryCode || countryMatches || isUpdating}
                    className="rounded-lg border border-border px-3 py-2 text-sm font-medium hover:bg-accent disabled:opacity-50">
                    {checkoutText("deliveryCountryApply")}
                  </button>
                </div>
                <p id="checkout-delivery-country-hint" className="mt-1 text-xs text-muted-foreground">
                  {checkoutText("deliveryCountryApplyHint")}
                </p>
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Город / Населенный пункт" : "City"}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <input
                  type="text"
                  name="city"
                  autoComplete="address-level2"
                  maxLength={100}
                  required
                  placeholder={isRu ? "Москва" : "New York"}
                  value={formData.city}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>

              <div className="sm:col-span-2">
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Улица, дом, квартира" : "Street Address & Apartment"}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <input
                  type="text"
                  name="streetAddress"
                  autoComplete="street-address"
                  maxLength={200}
                  required
                  placeholder={
                    isRu
                      ? "ул. Тверская, д. 10, кв. 25"
                      : "123 Main St, Apt 4B"
                  }
                  value={formData.streetAddress}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Почтовый индекс" : "Postal / ZIP Code"}
                </label>
                <input
                  type="text"
                  name="postalCode"
                  autoComplete="postal-code"
                  maxLength={24}
                  placeholder="101000"
                  value={formData.postalCode}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-semibold text-foreground">
                  {isRu ? "Комментарий к заказу" : "Order Notes"}
                </label>
                <input
                  type="text"
                  name="notes"
                  autoComplete="off"
                  maxLength={500}
                  placeholder={
                    isRu
                      ? "Код домофона, удобное время доставки"
                      : "Door code, delivery instructions"
                  }
                  value={formData.notes}
                  onChange={handleInputChange}
                  className="w-full rounded-xl border border-input bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                />
              </div>
            </div>
          </div>}

          {/* Section 3: Delivery Options */}
          <div className="rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs">
            <div className="flex items-center gap-3 border-b border-border/60 pb-4">
              <span className="flex h-7 w-7 items-center justify-center rounded-full bg-primary/10 text-xs font-bold text-primary">
                3
              </span>
              <h2 className="text-lg font-bold text-foreground">
                {isRu ? "Способ доставки" : "Delivery Method"}
              </h2>
            </div>

            <div className="mt-6 space-y-4">
              {!deliveryReady && <p role="status" className="text-sm text-muted-foreground">{deliveryError}</p>}
              {deliveryGroups?.length === 0 && (
                <p className="text-sm text-muted-foreground">{isRu ? "Доставка не требуется." : "No shipping is required."}</p>
              )}
              {deliveryGroups?.map((group, index) => {
                const selected = confirmedCheckoutShippingOption(group);
                const options = group.availableShippingOptions.filter((option) => option.active);
                const groupKey = checkoutDeliveryGroupKey(group);
                return (
                  <fieldset key={groupsAddressable ? groupKey : index}
                    disabled={!countryMatches || !groupsAddressable || isSubmitting || isUpdating}
                    className="min-w-0 space-y-2 rounded-xl border border-border p-3 sm:p-4">
                    <legend className="px-1 text-sm font-semibold">
                      {isRu ? `Группа доставки ${index + 1}` : `Delivery group ${index + 1}`} · {group.shippingProfileSlug}
                    </legend>
                    {groupsAddressable && options.length > 0 && group.selectedShippingOptionId && !selected && (
                      <p role="status" className="text-sm text-muted-foreground">
                        {checkoutText("deliverySelectionExpired")}
                      </p>
                    )}
                    {groupsAddressable && options.length === 0 && (
                      <p className="text-sm text-muted-foreground">
                        {checkoutText("deliveryNoOptions")}
                      </p>
                    )}
                    {groupsAddressable && options.map((option) => (
                      <label key={option.id} className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border p-3 text-sm">
                        <span className="flex min-w-0 items-center gap-2">
                          <input type="radio" name={`shippingOption-${index}`} checked={selected?.id === option.id}
                            onChange={() => void handleShippingOptionChange(groupKey, option.id)} />
                          <span className="break-words">{option.name}</span>
                        </span>
                        <span className="font-semibold tabular-nums">{option.amount} {option.currencyCode}</span>
                      </label>
                    ))}
                  </fieldset>
                );
              })}
            </div>
          </div>

          {paymentEnabled && (
            <section className="rounded-3xl border border-border bg-card p-6 sm:p-8">
              <h2 className="text-lg font-bold text-foreground">{checkoutText("paymentSection")}</h2>
              <p className="mt-2 text-sm text-muted-foreground">{checkoutText("paymentStatusNote")}</p>
            </section>
          )}
        </fieldset>

        {/* Right Column: Order Summary & Placement (4 cols) */}
        <div className="lg:col-span-5 xl:col-span-4">
          <div className="sticky top-6 rounded-3xl border border-border bg-card p-6 shadow-xs">
            <h3 className="text-base font-bold text-foreground pb-4 border-b border-border/80">
              {isRu ? "Ваш заказ" : "Order Summary"}
            </h3>

            {/* Items list */}
            <div className="mt-4 max-h-72 overflow-y-auto divide-y divide-border/60 pr-1">
              {cart.lineItems.map((item) => (
                <div key={item.id} className="py-3 flex items-center justify-between gap-3 text-xs">
                  <div className="flex-1 min-w-0">
                    <span className="font-semibold text-foreground truncate block">
                      {item.title}
                    </span>
                    <span className="text-muted-foreground block">
                      {item.quantity} x{" "}
                      {item.unitPrice} {item.currencyCode}
                    </span>
                  </div>
                  <span className="font-bold text-foreground shrink-0">
                    {item.totalPrice} {item.currencyCode}
                  </span>
                </div>
              ))}
            </div>

            {/* Calculations breakdown */}
            <div className="mt-6 border-t border-border pt-4 space-y-2.5 text-xs">
              <div className="flex justify-between text-muted-foreground">
                <span>{isRu ? "Товары" : "Subtotal"}</span>
                <span className="font-medium text-foreground">
                  {cart.subtotalAmount} {currencyCode}
                </span>
              </div>

              {hasPositiveAmount(cart.adjustmentTotal) && (
                <div className="flex justify-between text-destructive">
                  <span>{isRu ? "Скидка" : "Discount"}</span>
                  <span className="font-semibold">
                    -{cart.adjustmentTotal} {currencyCode}
                  </span>
                </div>
              )}

              <div className="flex justify-between text-muted-foreground">
                <span>{isRu ? "Доставка" : "Shipping"}</span>
                <span className="font-medium text-foreground">
                  {deliveryReady ? `${cart.shippingTotal} ${currencyCode}` : "—"}
                </span>
              </div>

              {deliveryReady && hasPositiveAmount(cart.taxTotal) && (
                <div className="flex justify-between text-muted-foreground">
                  <span>{isRu ? "Налоги" : "Taxes"}</span>
                  <span className="font-medium text-foreground">
                    {cart.taxTotal} {currencyCode}
                  </span>
                </div>
              )}

              <div className="flex justify-between border-t border-border pt-3 text-sm font-extrabold text-foreground">
                <span>{isRu ? "Итого к оплате" : "Total Amount"}</span>
                <span className="text-lg text-primary">
                  {deliveryReady ? `${cart.totalAmount} ${currencyCode}` : "—"}
                </span>
              </div>
            </div>

            {/* Submit Button */}
            <div className="mt-6 pt-2">
              <button
                type="submit"
                disabled={isSubmitting || (!deliveryReady && !unconfirmedInput)}
                className="w-full inline-flex h-12 items-center justify-center gap-2 rounded-xl bg-primary text-sm font-bold text-primary-foreground hover:bg-primary/95 transition shadow-sm disabled:cursor-not-allowed disabled:opacity-60 cursor-pointer"
              >
                {isSubmitting ? (
                  <>
                    <Loader2 className="h-4 w-4 animate-spin" />
                    <span>{isRu ? "Оформление заказа..." : "Processing..."}</span>
                  </>
                ) : (
                  <span>
                    {unconfirmedInput
                      ? (isRu ? "Повторить ту же отправку" : "Retry the same submission")
                      : deliveryReady
                      ? (isRu ? `Подтвердить заказ (${cart.totalAmount} ${currencyCode})` : `Place Order (${cart.totalAmount} ${currencyCode})`)
                      : (isRu ? "Подтвердить заказ" : "Place Order")}
                  </span>
                )}
              </button>
            </div>


          </div>
        </div>
      </form>
    </div>
  );
}
