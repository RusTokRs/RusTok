// The guard observes same-document navigations before the WASM client starts. External
// navigation invalidates this mount permanently; owner-controlled replacements preserve the
// current route and are the only history writes that do not invalidate it. This is an in-page
// consistency fence, not an authorization mechanism or a cross-tab lock.
export function installStorefrontNavigationGuard(win) {
  const property = "__rustokStorefrontNavigation";
  if (win[property]) {
    if (!win[property].current()) throw new Error("Storefront navigation is stale");
    return win[property];
  }
  const history = win.history;
  const originalPush = history.pushState;
  const originalReplace = history.replaceState;
  if (typeof originalPush !== "function" || typeof originalReplace !== "function") {
    throw new Error("Storefront history is unavailable");
  }
  let expected = win.location.href;
  let valid = true;
  const invalidate = () => {
    if (!valid) return;
    valid = false;
    win.dispatchEvent(new win.Event("rustok:storefront:navigation"));
  };
  // A document can be frozen with in-flight requests and restored with its
  // old Auth, capability and route projections intact. Retire that mount
  // before freezing it; a BFCache restoration must establish a fresh document.
  const restore = (event) => {
    if (!event.persisted) return;
    invalidate();
    win.location.reload();
  };
  const push = function (...args) {
    invalidate();
    return Reflect.apply(originalPush, this, args);
  };
  const replace = function (...args) {
    invalidate();
    return Reflect.apply(originalReplace, this, args);
  };
  const current = () => {
    if (valid && (history.pushState !== push || history.replaceState !== replace || win.location.href !== expected)) {
      invalidate();
    }
    return valid;
  };
  const guard = Object.freeze({
    current,
    replace(href) {
      if (!current() || typeof href !== "string") return false;
      try {
        const here = new URL(expected);
        const next = new URL(href, here);
        // The Product and Cart owners may change selectors, not the page or its fragment.
        if (next.origin !== here.origin || next.pathname !== here.pathname || next.hash !== here.hash) return false;
        Reflect.apply(originalReplace, history, [history.state, "", next.href]);
        expected = win.location.href;
        return true;
      } catch (_) {
        invalidate();
        return false;
      }
    },
  });
  try {
    history.pushState = push;
    history.replaceState = replace;
    if (history.pushState !== push || history.replaceState !== replace) throw new Error("History hooks are unavailable");
    win.addEventListener("popstate", invalidate);
    win.addEventListener("hashchange", invalidate);
    win.addEventListener("pagehide", invalidate);
    win.addEventListener("pageshow", restore);
    Object.defineProperty(win, property, { value: guard, configurable: false, writable: false });
  } catch (error) {
    if (history.pushState === push) history.pushState = originalPush;
    if (history.replaceState === replace) history.replaceState = originalReplace;
    win.removeEventListener("popstate", invalidate);
    win.removeEventListener("hashchange", invalidate);
    win.removeEventListener("pagehide", invalidate);
    win.removeEventListener("pageshow", restore);
    throw error;
  }
  return guard;
}

// Select exactly one WASM instance. Both roots in combined mode share Rust AuthContext.
export async function mountStorefrontBuyer(win, combined, load = (path) => import(path)) {
  const navigation = installStorefrontNavigationGuard(win);
  let client;
  let retired = false;
  const retire = () => {
    if (retired) return;
    retired = true;
    win.removeEventListener("rustok:storefront:navigation", retire);
    if (client) {
      if (combined) client.stop_combined_island_client();
      else client.stop_product_buyer_client();
    }
  };
  win.addEventListener("rustok:storefront:navigation", retire);
  try {
    if (combined) await load("/richtext/frame/leptos-adapter.mjs");
    const directory = combined ? "combined-islands" : "product-buyer";
    const module = await load(`/assets/${directory}/rustok_storefront.js`);
    await module.default(`/assets/${directory}/rustok_storefront_bg.wasm`);
    if (retired || !navigation.current()) throw new Error("Storefront changed while the client was loading");
    client = module;
    if (combined) client.start_combined_island_client();
    else client.start_product_buyer_client();
    if (!navigation.current()) throw new Error("Storefront retired during mount");
  } catch (error) {
    retire();
    throw error;
  }
}

// One same-origin Cart owner also supplies the Product buyer. Credentials stay in AuthProvider.
if (typeof document !== "undefined") {
  const product = document.querySelector("[data-product-buyer-island='true']");
  const host = document.querySelector("[data-rustok-cart-host='true']");
  const key = Symbol.for("rustok.storefront.cart-buyer-client");

  async function start() {
    if (!host || window[key]) return;
    window[key] = true;
    const combined = document.querySelector("script[data-rustok-combined-islands='true']") !== null;
    await mountStorefrontBuyer(window, combined);
  }

  start().catch(() => {
    window[key] = false;
    console.error("Cart and Product client could not start; purchases remain disabled.");
    if (host) host.setAttribute("data-rustok-cart-client-error", "true");
    const blog = document.querySelector("[data-blog-comment-island='true']");
    if (blog && document.querySelector("script[data-rustok-combined-islands='true']")) {
      blog.setAttribute("data-blog-comment-client-error", "true");
    }
    if (product) {
      product.setAttribute("data-product-buyer-client-error", "true");
      const notice = document.createElement("p");
      notice.setAttribute("role", "alert");
      notice.textContent = product.getAttribute("data-product-buyer-client-error-label") || "Product interaction is unavailable.";
      product.appendChild(notice);
    }
  });
}
