/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

export interface FlyActionDetail {
  kind: string;
  source?: HTMLElement;
  sourceId?: string | null;
  event?: string;
  payload?: Record<string, unknown>;
  provider?: string;
  action?: string;
  input?: Record<string, unknown>;
}

export type LandingBridgeError =
  | "buyer_handoff_invalid"
  | "catalog_handoff_invalid"
  | "product_handoff_invalid"
  | "cart_unavailable";

export interface LandingBridgeHandlers {
  isProductEnabled(): boolean;
  isCartEnabled(): boolean;
  openCatalog(query: URLSearchParams): void;
  openProduct(productId: string, query: URLSearchParams): void;
  openCart(): void;
  closeCart(): void;
  toggleCart(): void;
  navigate(href: string): void;
  reportError(error: LandingBridgeError): void;
  clearError(): void;
}

/** Validate the opaque payload of a custom `navigate` event before giving it to a router.
 * Keep the allowed forms aligned with Fly's authored navigation URL policy. */
export function safeNavigationHref(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const href = raw.trim();
  if (!href || href.length > 2048 || href.startsWith("//") || /[\s\\]/.test(href)) return null;
  for (const character of href) {
    const code = character.charCodeAt(0);
    if (code < 32 || (code >= 127 && code <= 159)) return null;
  }
  if (href.startsWith("/") || href.startsWith("#") || href.startsWith("?")) return href;
  if (/^(mailto|tel):.+/i.test(href)) return href;
  if (/^https?:\/\//i.test(href)) {
    try {
      const url = new URL(href);
      return (url.protocol === "https:" || url.protocol === "http:") && url.hostname ? href : null;
    } catch {
      return null;
    }
  }
  return null;
}

function isNonNilUuid(value: unknown): value is string {
  return typeof value === "string" &&
    /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value) &&
    !/^0{8}(?:-0{4}){3}-0{12}$/.test(value);
}

/** Author input identifies a Product and optionally a SKU; it never supplies a URL. */
function productActionSelection(payload: unknown): { productId: string; query: URLSearchParams } | null {
  if (!payload || typeof payload !== "object" || Array.isArray(payload)) return null;
  const data = payload as Record<string, unknown>;
  if (!Object.hasOwn(data, "productId") || !isNonNilUuid(data.productId) ||
      Object.keys(data).some((key) => key !== "productId" && key !== "variantId")) return null;
  const productId = data.productId.toLowerCase();
  const query = new URLSearchParams({ product_id: productId });
  if (Object.hasOwn(data, "variantId")) {
    if (!isNonNilUuid(data.variantId)) return null;
    query.set("variant_id", data.variantId.toLowerCase());
  }
  return { productId, query };
}

/** Project only public Product filters onto a catalog route chosen by the host. */
function catalogActionQuery(payload: unknown): URLSearchParams | null {
  if (payload == null) return new URLSearchParams();
  if (typeof payload !== "object" || Array.isArray(payload)) return null;
  const data = payload as Record<string, unknown>;
  const query = new URLSearchParams();
  if (Object.hasOwn(data, "categoryId")) {
    if (!isNonNilUuid(data.categoryId)) return null;
    query.set("category_id", data.categoryId.toLowerCase());
  }
  if (Object.hasOwn(data, "search")) {
    if (typeof data.search !== "string") return null;
    const search = data.search.trim();
    // Match Product's public title-search budget before serializing it into a URL.
    if (!search || search.length > 1022 || new TextEncoder().encode(search).length > 1022) return null;
    for (const character of search) {
      const code = character.charCodeAt(0);
      if (code < 32 || (code >= 127 && code <= 159)) return null;
    }
    query.set("search", search);
  }
  return query;
}

/**
 * A landing has no owner-confirmed Product/Pricing quote. Hand off the exact SKU and quantity to
 * a host-supplied Product buyer URL instead of creating a cart with invented pricing context.
 * The buyer validates the SKU, reads Pricing, and requires a separate purchase confirmation.
 */
export function buyerHandoffHref(data: Record<string, unknown>, origin: string): string | null {
  const href = data.buyerHref;
  const variant = data.variantId;
  if (typeof href !== "string" || !href.startsWith("/") || !safeNavigationHref(href) ||
      !isNonNilUuid(variant)) return null;
  const rawQuantity = data.quantity === undefined ? 1 : data.quantity;
  if ((typeof rawQuantity !== "number" &&
       (typeof rawQuantity !== "string" || !/^[0-9]{1,10}$/.test(rawQuantity))) ||
      !Number.isInteger(Number(rawQuantity)) || Number(rawQuantity) < 1 ||
      Number(rawQuantity) > 2147483647) return null;

  try {
    const url = new URL(href, origin);
    // The shared landing payload uses /[locale]/products/[handle] (the unprefixed form is
    // handed to this host's locale middleware). Leptos maps it to its module Product route.
    const route = /^\/(?:([^/]+)\/)?products\/([^/]+)\/?$/.exec(url.pathname);
    if (url.origin !== origin || !route) return null;
    // The host resolves locale support. Reject malformed or encoded path separators without
    // maintaining a second, narrower list of locales in this bridge.
    for (const segment of [route[1], route[2]]) {
      if (segment === undefined) continue;
      const decoded = decodeURIComponent(segment);
      if (!decoded || decoded.includes("/") || decoded.includes("\\")) return null;
      for (const character of decoded) {
        const code = character.charCodeAt(0);
        if (code < 32 || (code >= 127 && code <= 159)) return null;
      }
    }
    const keys = new Set<string>();
    for (const key of url.searchParams.keys()) {
      // Never overwrite a contradictory selection, cart recovery reference, or duplicate key.
      if (keys.has(key) || key === "handle" || key === "variant_id" || key === "quantity" ||
          key === "cart_id" || key.startsWith("axis.")) return null;
      keys.add(key);
    }
    url.searchParams.set("variant_id", variant.toLowerCase());
    url.searchParams.set("quantity", String(Number(rawQuantity)));
    return `${url.pathname}${url.search}${url.hash}`;
  } catch {
    return null;
  }
}

const LANDING_ROOT = "[data-fly-page-body], .fly-page-body";
// Shared with the canonical Fly runtime and native storefront placement.
// Authored HTML cannot register ownership by inventing a data attribute.
const OWNER_SURFACES = Symbol.for("rustok.fly.owner-surfaces");
type OwnerDocument = Document & { [OWNER_SURFACES]?: WeakMap<Element, number> };

/** Protect exact host-admitted portal targets for the lifetime of their owner. */
export function registerLandingOwnerSurfaces(
  targets: readonly (HTMLElement | undefined)[],
): () => void {
  const registrations: Array<{ owner: WeakMap<Element, number>; target: HTMLElement }> = [];
  for (const target of new Set(targets)) {
    if (!target) continue;
    const doc = target.ownerDocument as OwnerDocument;
    const owner = doc[OWNER_SURFACES] ??= new WeakMap<Element, number>();
    owner.set(target, (owner.get(target) ?? 0) + 1);
    registrations.push({ owner, target });
  }
  return () => {
    for (const { owner, target } of registrations.splice(0)) {
      const remaining = (owner.get(target) ?? 1) - 1;
      if (remaining > 0) owner.set(target, remaining);
      else owner.delete(target);
    }
  };
}

export function belongsToLanding(element: Element, root: HTMLElement): boolean {
  if (element.closest(LANDING_ROOT) !== root) return false;
  const owners = (root.ownerDocument as OwnerDocument)[OWNER_SURFACES];
  for (let node: Element | null = element; node && node !== root; node = node.parentElement) {
    if (owners?.has(node)) return false;
  }
  return true;
}

const PURCHASE_ACTIONS = new Set(["add_to_cart", "cart:add", "buy_now"]);
const CART_ACTIONS = new Set(["cart:open", "open_cart", "cart:close", "close_cart", "cart:toggle", "toggle_cart"]);
const CART_TRIGGER_SELECTOR = "[data-fly-island='cart_trigger']";
export const LANDING_CONTROL_SELECTOR =
  `[data-fly-action], ${CART_TRIGGER_SELECTOR}, [data-fly-island='cart_count'], [data-fly-host-product-disabled], [data-fly-host-cart-disabled]`;

function requiresProduct(event: string): boolean {
  return event === "catalog:open" || event === "product:open" || PURCHASE_ACTIONS.has(event);
}

function requiresCart(event: string): boolean {
  return PURCHASE_ACTIONS.has(event) || CART_ACTIONS.has(event);
}

/** The host capability projection changes controls without changing the published artifact. */
export function syncLandingCommerceActions(
  root: HTMLElement,
  productEnabled: boolean,
  cartEnabled: boolean,
): void {
  for (const control of root.querySelectorAll(LANDING_CONTROL_SELECTOR)) {
    if (!belongsToLanding(control, root)) continue;
    let action: FlyActionDetail | null = null;
    const raw = control.getAttribute("data-fly-action");
    if (raw && (!productEnabled || !cartEnabled)) {
      try { action = JSON.parse(raw); } catch { /* Invalid actions have no host behavior. */ }
    }
    const event = action?.kind === "emit_event" ? action.event ?? "" : "";
    const island = control.getAttribute("data-fly-island");
    control.toggleAttribute("data-fly-host-product-disabled", !productEnabled && requiresProduct(event));
    // An authored action takes precedence over the legacy cart_trigger click adapter.
    control.toggleAttribute("data-fly-host-cart-disabled", !cartEnabled && (
      requiresCart(event) || island === "cart_count" || (island === "cart_trigger" && !raw)
    ));
  }
}

// Fragment navigation must never fall through to the document's global ID lookup.
function scrollLandingFragment(root: HTMLElement, href: string): void {
  let id: string;
  try {
    id = decodeURIComponent(href.slice(1));
  } catch {
    return;
  }
  if (!id) return;
  const destination = Array.from(root.querySelectorAll("[id], a[name]"))
    .find((element) => belongsToLanding(element, root) &&
      (element.id === id || element.getAttribute("name") === id));
  if (!destination) return;
  const view = destination.ownerDocument.defaultView;
  const reduced = typeof view?.matchMedia === "function" && view.matchMedia("(prefers-reduced-motion: reduce)").matches;
  destination.scrollIntoView({ behavior: reduced ? "instant" : "smooth" });
}

/** Install one bridge on this landing, never on the host document or a different landing. */
export function installLandingBridge(root: HTMLElement, handlers: LandingBridgeHandlers): () => void {
  const handleFlyAction = (event: Event) => {
    if (!(event.target instanceof Element) || !belongsToLanding(event.target, root)) return;
    const detail = (event as CustomEvent<FlyActionDetail>).detail;
    // Provider actions belong to their named provider, not to a similarly named host event.
    if (!detail || detail.kind !== "emit_event") return;
    const eventName = detail.event || "";
    if ((requiresProduct(eventName) && !handlers.isProductEnabled()) ||
        (requiresCart(eventName) && !handlers.isCartEnabled())) return;
    const data = detail.payload || {};

    if (PURCHASE_ACTIONS.has(eventName)) {
      const href = buyerHandoffHref(data, root.ownerDocument.defaultView?.location.origin ?? "");
      if (!href) {
        handlers.reportError("buyer_handoff_invalid");
        return;
      }
      handlers.clearError();
      handlers.navigate(href);
    } else if (eventName === "catalog:open") {
      const query = catalogActionQuery(detail.payload);
      if (!query) {
        handlers.reportError("catalog_handoff_invalid");
        return;
      }
      handlers.clearError();
      handlers.openCatalog(query);
    } else if (eventName === "product:open") {
      const selection = productActionSelection(detail.payload);
      if (!selection) {
        handlers.reportError("product_handoff_invalid");
        return;
      }
      handlers.clearError();
      handlers.openProduct(selection.productId, selection.query);
    } else if (eventName === "cart:open" || eventName === "open_cart") {
      handlers.openCart();
    } else if (eventName === "cart:close" || eventName === "close_cart") {
      handlers.closeCart();
    } else if (eventName === "cart:toggle" || eventName === "toggle_cart") {
      handlers.toggleCart();
    } else if (eventName === "navigate") {
      const href = safeNavigationHref(data.href || data.url);
      if (href?.startsWith("#")) scrollLandingFragment(root, href);
      else if (href) handlers.navigate(href);
    }
  };

  const handleLinkClick = (event: MouseEvent) => {
    const target = event.target;
    if (!(target instanceof Element) || !belongsToLanding(target, root) || event.defaultPrevented ||
        event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const trigger = target.closest(CART_TRIGGER_SELECTOR);
    // A Fly action on the same click will be handled by the canonical runtime at document
    // level. Let that action own the click instead of toggling the cart twice.
    const action = target.closest("[data-fly-action]");
    if (action && root.contains(action)) {
      // Even an invalid or unavailable action must not expose a fragment to the host.
      const link = target.closest("a");
      if (link && root.contains(link) && (!link.target || link.target === "_self") &&
          !link.hasAttribute("download") && link.getAttribute("href")?.startsWith("#")) {
        event.preventDefault();
      }
      return;
    }
    if (trigger && root.contains(trigger)) {
      event.preventDefault();
      if (handlers.isCartEnabled()) handlers.toggleCart();
      return;
    }
    const anchor = target.closest("a");
    if (!anchor || !root.contains(anchor) || anchor.target && anchor.target !== "_self" ||
        anchor.hasAttribute("download") || anchor.hasAttribute("data-fly-action")) return;
    const href = anchor.getAttribute("href");
    if (!href) return;
    if (href.startsWith("#")) {
      event.preventDefault();
      scrollLandingFragment(root, href);
    } else if (href.startsWith("/") && safeNavigationHref(href)) {
      event.preventDefault();
      handlers.navigate(href);
    }
  };

  root.addEventListener("fly:action", handleFlyAction);
  root.addEventListener("click", handleLinkClick);
  return () => {
    root.removeEventListener("fly:action", handleFlyAction);
    root.removeEventListener("click", handleLinkClick);
  };
}
