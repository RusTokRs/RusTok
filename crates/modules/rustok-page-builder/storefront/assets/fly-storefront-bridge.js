/** Bridge Fly events from a landing to the RusToK storefront. */
(function () {
  "use strict";
  var STATE_KEY = Symbol.for("rustok.fly.storefront.bridge");
  var state = window[STATE_KEY] || { installed: false, count: null };
  window[STATE_KEY] = state;
  var forumPlacements = state.forumPlacements || (state.forumPlacements = new WeakMap());
  // Only exact host-admitted DOM nodes are registered. Authored attributes
  // cannot grant a live owner boundary. The canonical Fly runtime shares it.
  var OWNER_SURFACES = Symbol.for("rustok.fly.owner-surfaces");
  var ownerSurfaces = document[OWNER_SURFACES] || (document[OWNER_SURFACES] = new WeakMap());
  function markOwnerSurface(node) {
    ownerSurfaces.set(node, 1);
  }
  function ownerSurfaceBefore(element, root) {
    for (var node = element; node && node !== root; node = node.parentElement) {
      if (ownerSurfaces.has(node)) return true;
    }
    return false;
  }

  var purchaseActions = new Set(["add_to_cart", "cart:add", "buy_now"]);
  var cartActions = new Set(["cart:open", "open_cart", "cart:close", "close_cart", "cart:toggle", "toggle_cart"]);
  var cartTriggerSelector = "[data-fly-island='cart_trigger']";
  var controlSelector = "[data-fly-action], " + cartTriggerSelector +
    ", [data-fly-island='cart_count'], [data-fly-host-product-disabled], [data-fly-host-cart-disabled]";

  function requiresProduct(name) {
    return name === "catalog:open" || name === "product:open" || purchaseActions.has(name);
  }

  function requiresCart(name) {
    return purchaseActions.has(name) || cartActions.has(name);
  }

  function enabledModules() {
    // This is the existing host projection, not an author-supplied payload or module list.
    var nodes = document.querySelectorAll("meta[name='rustok-enabled-modules']");
    if (nodes.length !== 1 || nodes[0].parentElement !== document.head) return new Set();
    var content = nodes[0].getAttribute("content");
    if (!content || content.length > 16384) return new Set();
    var parts = content.split(",");
    var seen = new Set();
    for (var i = 0; i < parts.length; i++) {
      var slug = parts[i];
      if (!/^[a-z0-9](?:[a-z0-9_]{0,46}[a-z0-9])?$/.test(slug) || seen.has(slug)) return new Set();
      seen.add(slug);
    }
    return seen;
  }

  function placeShopCatalog(script) {
    // The inline SSR script belongs to this particular published Shop surface;
    // never discover a source inside an authored landing or from another page.
    if (!script || !script.nonce || !script.matches("script[data-fly-storefront-bridge='true']")) return;
    var host = script.parentElement;
    if (!host?.matches("[data-rustok-page-builder-storefront='true'][data-page-builder-body='artifact'][data-rustok-published-shop='true']")) return;
    var modules = enabledModules();
    if (!modules.has("pages") || !modules.has("commerce") || !modules.has("product")) return;
    var bodies = host.querySelectorAll(":scope > [data-fly-page-body='true']");
    var stagingNodes = host.querySelectorAll(":scope > div[data-rustok-shop-catalog-staging='true'][hidden]");
    if (bodies.length !== 1 || stagingNodes.length !== 1) return;
    var body = bodies[0];
    var staging = stagingNodes[0];

    function slotCategory(slot) {
      var raw = slot.getAttribute("data-rustok-shop-category");
      if (raw === null || raw === "") return "";
      if (raw.length !== 36 || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(raw)
          || raw === "00000000-0000-0000-0000-000000000000") return null;
      return raw;
    }

    function firstEmptySlot(kinds, checkCategory) {
      var selector = kinds.map(function (kind) {
        return "div[data-rustok-shop-catalog='" + kind + "']";
      }).join(",");
      var slots = body.querySelectorAll(selector);
      for (var i = 0; i < slots.length; i++) {
        var slot = slots[i];
        if (landingRoot(slot) !== body || slot.closest("[data-rustok-page-builder-storefront]") !== host) continue;
        if (slot.namespaceURI !== "http://www.w3.org/1999/xhtml" || slot.children.length
            || slot.textContent.trim() || (checkCategory && slotCategory(slot) === null)) continue;
        return slot;
      }
      return null;
    }

    function sourceFor(kind, category) {
      var sources = staging.querySelectorAll(":scope > div[data-rustok-shop-catalog-source='" + kind + "']");
      return sources.length === 1
        && (sources[0].getAttribute("data-rustok-shop-category") || "") === (category || "")
        ? sources[0] : null;
    }

    // Verify exact DOM placement independently of the server artifact analysis.
    var categories = firstEmptySlot(["categories-v1"]);
    var newProducts = firstEmptySlot(["new-products-4-v1", "new-products-v1", "new-products-12-v1"], true);
    var categorySource = sourceFor("categories-v1");
    if (categories || newProducts) {
      // Move existing host-rendered nodes only. A dedicated slot always suppresses overview.
      if (categories && categorySource) {
        markOwnerSurface(categorySource);
        categories.appendChild(categorySource);
      }
      var arrivalSource = newProducts && sourceFor(newProducts.getAttribute("data-rustok-shop-catalog"), slotCategory(newProducts));
      if (arrivalSource) {
        markOwnerSurface(arrivalSource);
        newProducts.appendChild(arrivalSource);
      }
      return;
    }

    var overview = firstEmptySlot(["v1"]);
    var productsSource = sourceFor("new-products-v1");
    if (overview && categorySource && productsSource) {
      staging.replaceChildren(categorySource, productsSource);
      markOwnerSurface(staging);
      overview.appendChild(staging);
      staging.hidden = false;
    }
  }

  function placeBlogEditorial(script) {
    if (!script || !script.nonce || !script.matches("script[data-fly-storefront-bridge='true']")) return;
    var host = script.parentElement;
    if (!host?.matches("[data-rustok-page-builder-storefront='true'][data-page-builder-body='artifact'][data-rustok-published-blog='true']")) return;
    var modules = enabledModules();
    if (!modules.has("pages") || !modules.has("blog")) return;
    var bodies = host.querySelectorAll(":scope > [data-fly-page-body='true']");
    var stagingNodes = host.querySelectorAll(":scope > div[data-rustok-blog-editorial-staging='true'][hidden]");
    if (bodies.length !== 1 || stagingNodes.length !== 1) return;
    var body = bodies[0];
    var staging = stagingNodes[0];
    ["featured-v1", "categories-v1", "latest-v1", "search-v1", "rss-v1", "tags-v1", "archive-v1"].forEach(function (kind) {
      var sources = staging.querySelectorAll(":scope > div[data-rustok-blog-editorial-source='" + kind + "']");
      if (sources.length !== 1) return;
      var slots = body.querySelectorAll("div[data-rustok-blog-editorial='" + kind + "']");
      for (var i = 0; i < slots.length; i++) {
        var slot = slots[i];
        if (landingRoot(slot) !== body || slot.closest("[data-rustok-page-builder-storefront]") !== host ||
            slot.namespaceURI !== "http://www.w3.org/1999/xhtml" || slot.children.length || slot.textContent.trim()) continue;
        markOwnerSurface(sources[0]);
        slot.appendChild(sources[0]);
        break;
      }
    });
  }

  function placeForumWorkspace(script, previous) {
    if (!script || !script.nonce || !script.matches("script[data-fly-storefront-bridge='true']")) return null;
    // Refresh is admitted only by the same already-observed SSR host, even
    // if hydration removed the original script or moved the workspace.
    var host = previous ? previous.host : script.parentElement;
    if (!host?.matches("[data-rustok-page-builder-storefront='true'][data-page-builder-body='artifact'][data-rustok-published-forum='true']")) return null;
    var modules = enabledModules();
    if (!modules.has("pages") || !modules.has("forum")) {
      previous?.parts.forEach(function (part) {
        part.nodes.forEach(function (entry) {
          if (entry.node.parentElement === part.target) entry.node.remove();
        });
      });
      return null;
    }
    var bodies = host.querySelectorAll(":scope > [data-fly-page-body='true']");
    var sources = host.querySelectorAll(":scope > div[data-rustok-forum-workspace-source='true']");
    if (bodies.length !== 1 || sources.length > 1) return null;
    var body = bodies[0];
    if (previous && previous.body !== body) return null;
    var source = previous?.source;
    if (!source || !host.contains(source)) {
      if (previous) {
        // Only discard nodes that this bridge previously placed. Authored DOM
        // and parts owned by another landing are not candidates for cleanup.
        previous.parts.forEach(function (part) {
          part.nodes.forEach(function (entry) {
            if (entry.node.parentElement === part.target) entry.node.remove();
          });
        });
      }
      if (sources.length !== 1) return null;
      source = sources[0];
      previous = { host: host, body: body, source: source, script: script, parts: new Map(), targets: new Map(), workspace: null };
      // Capture only empty authored targets before moving the owner workspace.
      // A live Forum post cannot introduce new targets on a later refresh.
      ["v1", "categories-v1", "topics-v1", "tags-v1", "opening-v1", "replies-v1",
        "outline-v1", "composer-v1", "breadcrumbs-v1", "actions-v1", "new-topic-v1", "listing-header-v1", "feed-filters-v1", "related-topics-v1"].forEach(function (kind) {
        for (var slot of body.querySelectorAll("div[data-rustok-forum-workspace='" + kind + "']")) {
          if (landingRoot(slot) !== body || slot.closest("[data-rustok-page-builder-storefront]") !== host ||
              slot.namespaceURI !== "http://www.w3.org/1999/xhtml" || source.contains?.(slot) ||
              slot.children.length || slot.textContent.trim()) continue;
          previous.targets.set(kind, slot);
          break;
        }
      });
    } else if (sources.length && sources[0] !== source) {
      return null;
    }
    previous.script = script;

    function ownedBySlot(entry, part) {
      return entry.node.parentElement === part.target;
    }
    // Resource and viewer scopes remain under the owner workspace. Their
    // disappearance retires just the moved nodes that belonged to that scope.
    previous.parts.forEach(function (part) {
      part.nodes = part.nodes.filter(function (entry) {
        if (!ownedBySlot(entry, part)) return false;
        if (entry.owner !== source && !source.contains(entry.owner)) {
          entry.node.remove();
          return false;
        }
        return true;
      });
    });

    function target(kind) {
      var slot = previous.targets.get(kind);
      if (!slot || landingRoot(slot) !== body || slot.closest("[data-rustok-page-builder-storefront]") !== host ||
          slot.namespaceURI !== "http://www.w3.org/1999/xhtml" || source.contains?.(slot)) return null;
      if (slot.getAttribute && slot.getAttribute("data-rustok-forum-workspace") !== kind) return null;
      var placed = previous.parts.get(kind);
      if (placed) {
        var managed = placed.nodes.map(function (entry) { return entry.node; });
        // Only our exact previously moved nodes, whitespace and comments may
        // occupy this slot on refresh. Never erase authored children.
        if (Array.from(slot.childNodes).some(function (child) {
          return !managed.includes(child) && child.nodeType !== 8 &&
            !(child.nodeType === 3 && !child.textContent.trim());
        })) return null;
      } else if (slot.children.length || slot.textContent.trim()) {
        return null;
      }
      return slot;
    }

    function ownerOf(node, placed) {
      var existing = placed?.nodes.find(function (entry) { return entry.node === node; });
      if (existing) return existing.owner;
      var owner = node.closest?.("[data-rustok-forum-result-root='true'],[data-rustok-forum-scope-root='true']");
      return owner && source.contains(owner) ? owner : source;
    }
    function transfer(kind, nodes) {
      var slot = target(kind);
      if (!slot) return false;
      var placed = previous.parts.get(kind);
      var entries = nodes.map(function (node) {
        return { node: node, owner: ownerOf(node, placed) };
      });
      if (placed) {
        placed.nodes.forEach(function (entry) {
          if (!nodes.includes(entry.node) && ownedBySlot(entry, placed)) entry.node.remove();
        });
      }
      // Avoid detaching an already-placed control on a reply/feed refresh.
      entries.forEach(function (entry) {
        markOwnerSurface(entry.node);
        if (entry.node.parentElement !== slot) slot.appendChild(entry.node);
      });
      previous.parts.set(kind, { target: slot, nodes: entries });
      return true;
    }

    var categories = source.querySelectorAll("div[data-rustok-forum-part-source='categories-v1']");
    if (source.getAttribute("data-rustok-forum-categories-enabled") === "true" && categories.length === 1) {
      transfer("categories-v1", [categories[0]]);
    }

    var topicParts = source.querySelectorAll("div[data-rustok-forum-part-source='topics-v1']");
    var controls = source.querySelectorAll("div[data-rustok-forum-feed-controls-source='true']");
    var oldTopics = previous.parts.get("topics-v1");
    var retainedControls = oldTopics?.nodes.find(function (entry) {
      return entry.node.getAttribute?.("data-rustok-forum-feed-controls-source") === "true";
    });
    var control = controls.length === 1 ? controls[0] : controls.length === 0 ? retainedControls?.node : null;
    var separateFilters = source.getAttribute("data-rustok-forum-feed-filters-enabled") === "true";
    if (source.getAttribute("data-rustok-forum-topics-enabled") === "true" && topicParts.length === 1 && (separateFilters || control)) {
      var grid = topicParts[0].parentElement;
      var feedNodes = separateFilters ? [topicParts[0]] : [control, topicParts[0]];
      if (grid?.matches("[data-rustok-forum-feed-grid='true']") &&
          transfer("topics-v1", feedNodes)) {
        grid.classList.remove("xl:grid-cols-[16rem_minmax(0,1fr)_24rem]", "xl:grid-cols-[minmax(0,1fr)_24rem]");
        if (grid.getAttribute("data-rustok-forum-has-rail") === "true") grid.classList.add("xl:grid-cols-[16rem_minmax(0,1fr)]");
      }
    }

    // Extract nested tags before relocating their containing opening block.
    ["tags", "opening", "replies", "outline", "composer", "breadcrumbs", "actions", "new-topic", "listing-header", "feed-filters", "related-topics"].forEach(function (kind) {
      if (source.getAttribute("data-rustok-forum-" + kind + "-enabled") !== "true") return;
      var parts = source.querySelectorAll("div[data-rustok-forum-part-source='" + kind + "-v1']");
      if (parts.length !== 1) return;
      var parent = parts[0].parentElement;
      if (transfer(kind + "-v1", [parts[0]]) &&
          parent?.matches("aside[data-rustok-forum-thread-root='true']") && !parent.children.length) parent.hidden = true;
    });
    // The route-owned workspace is itself moved only once. Unplaced parts
    // remain inside it; later resource changes use the retained source.
    if (!previous.workspace) {
      var workspace = target("v1");
      if (workspace) {
        markOwnerSurface(source);
        workspace.appendChild(source);
        previous.workspace = workspace;
      }
    }
    return previous;
  }

  function cartAvailable(modules) {
    // The Leptos host's Cart UI is composed only when both owners are enabled.
    return modules.has("cart") && modules.has("commerce");
  }

  function syncCommerceActions() {
    var modules = enabledModules();
    var productEnabled = modules.has("product");
    var cartEnabled = cartAvailable(modules);
    var roots = document.querySelectorAll("[data-fly-page-body]");
    for (var i = 0; i < roots.length; i++) {
      var controls = roots[i].querySelectorAll(controlSelector);
      for (var j = 0; j < controls.length; j++) {
        var control = controls[j];
        if (landingRoot(control) !== roots[i]) continue;
        var raw = control.getAttribute("data-fly-action");
        var action = null;
        if (raw && (!productEnabled || !cartEnabled)) {
          try { action = JSON.parse(raw); } catch { /* Invalid actions have no host behavior. */ }
        }
        var name = action?.kind === "emit_event" ? action.event || "" : "";
        var island = control.getAttribute("data-fly-island");
        control.toggleAttribute("data-fly-host-product-disabled", !productEnabled && requiresProduct(name));
        // An authored action takes precedence over the legacy cart_trigger click adapter.
        control.toggleAttribute("data-fly-host-cart-disabled", !cartEnabled && (
          requiresCart(name) || island === "cart_count" || (island === "cart_trigger" && !raw)
        ));
      }
      var errors = roots[i].parentElement?.querySelectorAll(":scope > [data-fly-bridge-error]");
      for (var k = 0; errors && k < errors.length; k++) {
        var code = errors[k].getAttribute("data-fly-bridge-error");
        if ((!cartEnabled && (code === "cart_unavailable" || code === "buyer_handoff_invalid")) ||
            (!productEnabled && (code === "buyer_handoff_invalid" || code === "catalog_handoff_invalid" || code === "product_handoff_invalid"))) {
          errors[k].hidden = true;
        }
      }
    }
  }

  // With no Cart owner connected, an authored "0" is not evidence of an empty cart.
  // Re-run on each included script so multiple independently rendered landings synchronize.
  function syncCounters() {
    var counters = document.querySelectorAll("[data-fly-page-body] [data-fly-island='cart_count']");
    if (!cartAvailable(enabledModules())) state.count = null;
    for (var i = 0; i < counters.length; i++) {
      var root = counters[i].closest?.("[data-fly-page-body]") || null;
      if (ownerSurfaceBefore(counters[i], root)) continue;
      counters[i].textContent = state.count === null ? "—" : String(state.count);
      counters[i].setAttribute("data-fly-cart-count-status", state.count === null ? "unknown" : "confirmed");
    }
  }
  placeShopCatalog(document.currentScript);
  placeBlogEditorial(document.currentScript);
  var forumScript = document.currentScript;
  var forumHost = forumScript?.parentElement;
  var forumPlacement = placeForumWorkspace(forumScript, forumHost && forumPlacements.get(forumHost));
  if (forumPlacement) forumPlacements.set(forumPlacement.host, forumPlacement);
  syncCounters();
  syncCommerceActions();
  if (state.installed) return;
  state.installed = true;

  // Inline scripts inserted by client navigation need not execute. Keep newly mounted landing
  // counters in sync with the owner's last observation without reinstalling event listeners.
  var counterSelector = "[data-fly-island='cart_count']";
  var observer = new MutationObserver(function (records) {
    var countersChanged = false;
    var actionsChanged = false;
    var changedForumHosts = new Set();
    for (var i = 0; i < records.length; i++) {
      if (records[i].type === "attributes") {
        actionsChanged = true;
        if (records[i].attributeName === "data-fly-island") countersChanged = true;
      }
      if (records[i].type === "childList") {
        var mutationTarget = records[i].target;
        var forumHost = mutationTarget?.closest?.("[data-rustok-page-builder-storefront='true']");
        var placement = forumHost && forumPlacements.get(forumHost);
        if (placement && (mutationTarget === forumHost || placement.source.contains(mutationTarget))) {
          changedForumHosts.add(forumHost);
        }
      }
      var added = records[i].addedNodes;
      for (var j = 0; j < added.length; j++) {
        var node = added[j];
        if (node.nodeType !== 1) continue;
        if (node.matches(counterSelector) || node.querySelector(counterSelector)) countersChanged = true;
        if (node.matches(controlSelector) || node.querySelector(controlSelector)) actionsChanged = true;
      }
    }
    changedForumHosts.forEach(function (host) {
      var placement = forumPlacements.get(host);
      var refreshed = placeForumWorkspace(placement.script, placement);
      if (refreshed) forumPlacements.set(host, refreshed);
      else forumPlacements.delete(host);
    });
    if (countersChanged) syncCounters();
    if (actionsChanged) syncCommerceActions();
  });
  observer.observe(document.documentElement, {
    childList: true, subtree: true, attributes: true, attributeFilter: ["data-fly-action", "data-fly-island"]
  });
  window.addEventListener("rustok:storefront:enabled-modules", function () {
    syncCommerceActions();
    // Dropping the capability invalidates a count even before the Cart owner responds.
    if (!cartAvailable(enabledModules())) forgetCount();
  });
  window.addEventListener("pageshow", syncCommerceActions);

  function landingRoot(element) {
    var root = element && typeof element.closest === "function"
      ? element.closest("[data-fly-page-body]") : null;
    return root && !ownerSurfaceBefore(element, root) ? root : null;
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

  // Keep this payload in lockstep with the Next bridge. Neither author IDs nor
  // other event keys can choose a route, submit a purchase or add pricing state.
  function productActionQuery(payload) {
    if (!payload || typeof payload !== "object" || Array.isArray(payload)) return null;
    if (!Object.hasOwn(payload, "productId") || !isNonNilUuid(payload.productId) ||
        Object.keys(payload).some((key) => key !== "productId" && key !== "variantId")) return null;
    var query = new URLSearchParams({ product_id: payload.productId.toLowerCase() });
    if (Object.hasOwn(payload, "variantId")) {
      if (!isNonNilUuid(payload.variantId)) return null;
      query.set("variant_id", payload.variantId.toLowerCase());
    }
    return query;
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
    var modules = enabledModules();
    if ((requiresProduct(name) && !modules.has("product")) ||
        (requiresCart(name) && !cartAvailable(modules))) return;
    var data = detail.payload || {};

    if (purchaseActions.has(name)) {
      var buyerHref = buyerHandoffHref(data);
      if (!buyerHref) {
        reportError(root, "buyer_handoff_invalid");
        return;
      }
      reportError(root, null);
      window.location.assign(buyerHref);
    } else if (name === "catalog:open" || name === "product:open") {
      // Only the host-rendered sibling may supply the route; never read an authored payload
      // or a matching marker within the landing's HTML.
      var marker = root.parentElement?.querySelector(":scope > [data-fly-host-catalog-href]");
      var catalogHref = marker?.getAttribute("data-fly-host-catalog-href");
      if (!catalogHref) return;
      var isProduct = name === "product:open";
      var query = isProduct ? productActionQuery(detail.payload) : catalogActionQuery(detail.payload);
      if (!query) {
        reportError(root, isProduct ? "product_handoff_invalid" : "catalog_handoff_invalid");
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
    var trigger = target.closest(cartTriggerSelector);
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
      if (cartAvailable(enabledModules())) cartAction(root, "toggle");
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
    if (cartAvailable(enabledModules())) {
      window.dispatchEvent(new CustomEvent("rustok:cart:request-count"));
    }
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
