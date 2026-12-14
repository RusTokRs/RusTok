/** Bridge Fly events from a landing to the RusToK storefront. */
(function () {
  "use strict";
  var STATE_KEY = Symbol.for("rustok.fly.storefront.bridge");
  var state = window[STATE_KEY] || { installed: false, count: null };
  window[STATE_KEY] = state;

  var productActions = new Set(["catalog:open", "add_to_cart", "cart:add", "buy_now"]);
  var actionSelector = "[data-fly-action], [data-fly-host-product-disabled]";

  function isProductEnabled() {
    // This is the existing host projection, not an author-supplied payload or module list.
    var nodes = document.querySelectorAll("meta[name='rustok-enabled-modules']");
    if (nodes.length !== 1 || nodes[0].parentElement !== document.head) return false;
    var content = nodes[0].getAttribute("content");
    if (!content || content.length > 16384) return false;
    var parts = content.split(",");
    var seen = new Set();
    for (var i = 0; i < parts.length; i++) {
      var slug = parts[i];
      if (!/^[a-z0-9](?:[a-z0-9_]{0,46}[a-z0-9])?$/.test(slug) || seen.has(slug)) return false;
      seen.add(slug);
    }
    return seen.has("product");
  }

  function syncProductActions() {
    var enabled = isProductEnabled();
    var roots = document.querySelectorAll("[data-fly-page-body]");
    for (var i = 0; i < roots.length; i++) {
      var controls = roots[i].querySelectorAll(actionSelector);
      for (var j = 0; j < controls.length; j++) {
        var control = controls[j];
        if (landingRoot(control) !== roots[i]) continue;
        var action = null;
        if (!enabled) {
          try { action = JSON.parse(control.getAttribute("data-fly-action")); }
          catch { /* Invalid actions have no host behavior. */ }
        }
        control.toggleAttribute("data-fly-host-product-disabled",
          action?.kind === "emit_event" && productActions.has(action.event));
      }
      if (!enabled) {
        var errors = roots[i].parentElement?.querySelectorAll(
          ":scope > [data-fly-bridge-error='buyer_handoff_invalid'], :scope > [data-fly-bridge-error='catalog_handoff_invalid']"
        );
        for (var k = 0; errors && k < errors.length; k++) errors[k].hidden = true;
      }
    }
  }

  // With no Cart owner connected, an authored "0" is not evidence of an empty cart.
  // Re-run on each included script so multiple independently rendered landings synchronize.
  function syncCounters() {
    var counters = document.querySelectorAll("[data-fly-page-body] [data-fly-island='cart_count']");
    for (var i = 0; i < counters.length; i++) {
      counters[i].textContent = state.count === null ? "—" : String(state.count);
      counters[i].setAttribute("data-fly-cart-count-status", state.count === null ? "unknown" : "confirmed");
    }
  }
  syncCounters();
  syncProductActions();
  if (state.installed) return;
  state.installed = true;

  // Inline scripts inserted by client navigation need not execute. Keep newly mounted landing
  // counters in sync with the owner's last observation without reinstalling event listeners.
  var counterSelector = "[data-fly-island='cart_count']";
  var observer = new MutationObserver(function (records) {
    var countersChanged = false;
    var actionsChanged = false;
    for (var i = 0; i < records.length; i++) {
      if (records[i].type === "attributes") actionsChanged = true;
      var added = records[i].addedNodes;
      for (var j = 0; j < added.length; j++) {
        var node = added[j];
        if (node.nodeType !== 1) continue;
        if (node.matches(counterSelector) || node.querySelector(counterSelector)) countersChanged = true;
        if (node.matches(actionSelector) || node.querySelector(actionSelector)) actionsChanged = true;
      }
    }
    if (countersChanged) syncCounters();
    if (actionsChanged) syncProductActions();
  });
  observer.observe(document.documentElement, {
    childList: true, subtree: true, attributes: true, attributeFilter: ["data-fly-action"]
  });
  window.addEventListener("rustok:storefront:enabled-modules", syncProductActions);
  window.addEventListener("pageshow", syncProductActions);

  function landingRoot(element) {
    return element && typeof element.closest === "function"
      ? element.closest("[data-fly-page-body]") : null;
  }

  // Fragment navigation must never fall through to the document's global ID lookup.
  function scrollLandingFragment(root, href) {
    var id;
    try {
      id = decodeURIComponent(href.slice(1));
    } catch {
      return;
    }
    if (!id) return;
    var candidates = root.querySelectorAll("[id], a[name]");
    for (var i = 0; i < candidates.length; i++) {
      var candidate = candidates[i];
      if (landingRoot(candidate) !== root ||
          (candidate.id !== id && candidate.getAttribute("name") !== id)) continue;
      var view = candidate.ownerDocument.defaultView;
      var reduced = view && typeof view.matchMedia === "function" &&
        view.matchMedia("(prefers-reduced-motion: reduce)").matches;
      candidate.scrollIntoView({ behavior: reduced ? "instant" : "smooth" });
      return;
    }
  }

  // fly:action payloads are opaque author data. They have not passed the typed
  // navigate_url validator, so check them before asking the browser to navigate.
  function safeNavigationHref(raw) {
    if (typeof raw !== "string") return null;
    var href = raw.trim();
    if (!href || href.length > 2048 || href.startsWith("//") || /[\s\\]/.test(href)) return null;
    for (var i = 0; i < href.length; i++) {
      var code = href.charCodeAt(i);
      if (code < 32 || (code >= 127 && code <= 159)) return null;
    }
    if (href.startsWith("/") || href.startsWith("#") || href.startsWith("?")) return href;
    if (/^(mailto|tel):.+/i.test(href)) return href;
    if (/^https?:\/\//i.test(href)) {
      try {
        var url = new URL(href);
        return (url.protocol === "https:" || url.protocol === "http:") && url.hostname ? href : null;
      } catch {
        return null;
      }
    }
    return null;
  }

  // Keep this handoff in lockstep with the Next storefront. An authored landing has no
  // owner-confirmed price; the Product buyer validates/quotes and asks for confirmation.
  function isNonNilUuid(value) {
    return typeof value === "string" &&
      /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value) &&
      !/^0{8}(?:-0{4}){3}-0{12}$/.test(value);
  }

  // Only the host may choose a route. Mirror the Next bridge's public filter allowlist.
  function catalogActionQuery(payload) {
    if (payload == null) return new URLSearchParams();
    if (typeof payload !== "object" || Array.isArray(payload)) return null;
    var query = new URLSearchParams();
    if (Object.hasOwn(payload, "categoryId")) {
      if (!isNonNilUuid(payload.categoryId)) return null;
      query.set("category_id", payload.categoryId.toLowerCase());
    }
    if (Object.hasOwn(payload, "search")) {
      if (typeof payload.search !== "string") return null;
      var search = payload.search.trim();
      if (!search || search.length > 1022 || new TextEncoder().encode(search).length > 1022) return null;
      for (var character of search) {
        var code = character.charCodeAt(0);
        if (code < 32 || (code >= 127 && code <= 159)) return null;
      }
      query.set("search", search);
    }
    return query;
  }

  function buyerHandoffHref(data) {
    var href = data.buyerHref;
    var variant = data.variantId;
    if (typeof href !== "string" || !href.startsWith("/") || !safeNavigationHref(href) ||
        !isNonNilUuid(variant)) return null;
    var rawQuantity = data.quantity === undefined ? 1 : data.quantity;
    if ((typeof rawQuantity !== "number" &&
         (typeof rawQuantity !== "string" || !/^[0-9]{1,10}$/.test(rawQuantity))) ||
        !Number.isInteger(Number(rawQuantity)) || Number(rawQuantity) < 1 ||
        Number(rawQuantity) > 2147483647) return null;
    try {
      var url = new URL(href, window.location.origin);
      // Published landing payloads are shared across both hosts. The canonical buyerHref uses
      // /[locale]/products/[handle]; this host maps it to its Product module route and handle.
      var route = /^\/(?:([^/]+)\/)?products\/([^/]+)\/?$/.exec(url.pathname);
      if (url.origin !== window.location.origin || !route) return null;
      var segments = [route[1], route[2]];
      for (var i = 0; i < segments.length; i++) {
        if (segments[i] === undefined) continue;
        var segment = decodeURIComponent(segments[i]);
        if (!segment || segment.includes("/") || segment.includes("\\")) return null;
        for (var j = 0; j < segment.length; j++) {
          var code = segment.charCodeAt(j);
          if (code < 32 || (code >= 127 && code <= 159)) return null;
        }
      }
      var keys = new Set();
      for (var key of url.searchParams.keys()) {
        if (keys.has(key) || key === "handle" || key === "variant_id" || key === "quantity" ||
            key === "cart_id" || key.startsWith("axis.")) return null;
        keys.add(key);
      }
      var query = new URLSearchParams();
      query.set("handle", decodeURIComponent(route[2]));
      for (var entry of url.searchParams) query.append(entry[0], entry[1]);
      query.set("variant_id", variant.toLowerCase());
      query.set("quantity", String(Number(rawQuantity)));
      return (route[1] ? "/" + route[1] : "") + "/modules/products?" + query.toString() + url.hash;
    } catch {
      return null;
    }
  }

  function reportError(root, code) {
    var host = root.parentElement;
    if (host) {
      var errors = host.querySelectorAll(":scope > [data-fly-bridge-error]");
      for (var i = 0; i < errors.length; i++) {
        errors[i].hidden = errors[i].getAttribute("data-fly-bridge-error") !== code;
      }
    }
    if (code) root.dispatchEvent(new CustomEvent("fly:bridge-error", { bubbles: true, detail: { code: code } }));
  }

  function cartAction(root, name) {
    // A real host consumer acknowledges by preventDefault(). Without one, surface an error
    // instead of claiming a cart drawer was opened or changed.
    var handled = !window.dispatchEvent(new CustomEvent("rustok:cart:" + name, {
      bubbles: true, cancelable: true, detail: { source: root }
    }));
    reportError(root, handled ? null : "cart_unavailable");
  }

  window.addEventListener("fly:action", function (event) {
    var root = landingRoot(event.target);
    if (!root) return;
    var detail = event.detail || {};
    // Named provider actions belong to their provider, not a similarly named host event.
    if (detail.kind !== "emit_event") return;
    var name = detail.event || "";
    if (productActions.has(name) && !isProductEnabled()) return;
    var data = detail.payload || {};

    if (name === "add_to_cart" || name === "cart:add" || name === "buy_now") {
      var buyerHref = buyerHandoffHref(data);
      if (!buyerHref) {
        reportError(root, "buyer_handoff_invalid");
        return;
      }
      reportError(root, null);
      window.location.assign(buyerHref);
    } else if (name === "catalog:open") {
      // Only the host-rendered sibling may supply the route; never read an authored payload
      // or a matching marker within the landing's HTML.
      var marker = root.parentElement?.querySelector(":scope > [data-fly-host-catalog-href]");
      var catalogHref = marker?.getAttribute("data-fly-host-catalog-href");
      if (!catalogHref) return;
      var query = catalogActionQuery(detail.payload);
      if (!query) {
        reportError(root, "catalog_handoff_invalid");
        return;
      }
      reportError(root, null);
      window.location.assign(query.size ? catalogHref + "?" + query.toString() : catalogHref);
    } else if (name === "cart:open" || name === "open_cart") {
      cartAction(root, "open");
    } else if (name === "cart:close" || name === "close_cart") {
      cartAction(root, "close");
    } else if (name === "cart:toggle" || name === "toggle_cart") {
      cartAction(root, "toggle");
    } else if (name === "navigate") {
      var href = safeNavigationHref(data.href || data.url);
      if (href && href.startsWith("#")) scrollLandingFragment(root, href);
      else if (href) window.location.assign(href);
    }
  });

  document.addEventListener("click", function (event) {
    var target = event.target;
    var root = landingRoot(target);
    if (!root || event.defaultPrevented || event.button !== 0 || event.metaKey ||
        event.ctrlKey || event.shiftKey || event.altKey) return;
    var trigger = target.closest("[data-fly-island='cart_trigger']");
    // The canonical action runtime handles a co-located Fly action; do not toggle twice.
    var action = target.closest("[data-fly-action]");
    if (action && root.contains(action)) {
      // Even an invalid or unavailable action must not expose a fragment to the host.
      var link = target.closest("a");
      if (link && root.contains(link) && (!link.target || link.target === "_self") &&
          !link.hasAttribute("download") && (link.getAttribute("href") || "").startsWith("#")) {
        event.preventDefault();
      }
      return;
    }
    if (trigger && root.contains(trigger)) {
      event.preventDefault();
      cartAction(root, "toggle");
      return;
    }
    var anchor = target.closest("a");
    if (!anchor || !root.contains(anchor) || (anchor.target && anchor.target !== "_self") ||
        anchor.hasAttribute("download") || anchor.hasAttribute("data-fly-action")) return;
    var href = anchor.getAttribute("href");
    if (!href || !href.startsWith("#")) return;
    event.preventDefault();
    scrollLandingFragment(root, href);
  });

  window.addEventListener("rustok:cart:updated", function (event) {
    var detail = event.detail || {};
    if (detail.status === "unknown") {
      // The owner must invalidate observations on an auth, tenant, capability, or restore change.
      state.count = null;
      syncCounters();
      return;
    }
    var count = typeof detail.count !== "undefined" ? detail.count : detail.itemCount;
    if (typeof count === "number" && Number.isSafeInteger(count) && count >= 0) {
      state.count = count;
      syncCounters();
    }
  });
  // This bridge caches only a display observation, not a verified Cart scope.
  // A cached value must not survive auth/tenant changes or BFCache restoration,
  // including when the Cart owner has not mounted or has already been disposed.
  function forgetCount() {
    state.count = null;
    syncCounters();
  }
  function requestCurrentCount() {
    forgetCount();
    window.dispatchEvent(new CustomEvent("rustok:cart:request-count"));
  }
  window.addEventListener("rustok:auth:scope-change", forgetCount);
  window.addEventListener("rustok:storefront:tenant-changed", forgetCount);
  window.addEventListener("storage", function (event) {
    if (event.key === null || event.key === "rustok-auth-scope-change" ||
        event.key === "rustok-admin-tenant") forgetCount();
  });
  window.addEventListener("pagehide", forgetCount);
  window.addEventListener("pageshow", requestCurrentCount);
  window.addEventListener("focus", requestCurrentCount);

  // If Cart mounted before this landing, ask it to republish its current scoped observation.
  // With no owner the count remains unknown; this event cannot grant a capability.
  requestCurrentCount();
})();
