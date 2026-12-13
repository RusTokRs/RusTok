import assert from "node:assert/strict";
import { test } from "node:test";
import { installStorefrontNavigationGuard, mountStorefrontBuyer } from "../public/assets/product-buyer-bootstrap.js";

function browser() {
  const win = new EventTarget();
  win.Event = Event;
  win.location = { href: "https://shop.example/en/product?quantity=1#details" };
  win.history = {
    state: { retained: true },
    pushState(state, _title, href) {
      this.state = state;
      if (href !== undefined && href !== null) win.location.href = new URL(href, win.location.href).href;
    },
    replaceState(state, _title, href) {
      this.state = state;
      if (href !== undefined && href !== null) win.location.href = new URL(href, win.location.href).href;
    },
  };
  return win;
}

test("combined composition loads one WASM and retires both roots through one export", async () => {
  const win = browser();
  const loads = [];
  const calls = [];
  await mountStorefrontBuyer(win, true, async (path) => {
    loads.push(path);
    return {
      default: async (wasm) => calls.push(wasm),
      start_combined_island_client: () => calls.push("start"),
      stop_combined_island_client: () => calls.push("stop"),
    };
  });
  assert.deepEqual(loads, ["/richtext/frame/leptos-adapter.mjs", "/assets/combined-islands/rustok_storefront.js"]);
  assert.deepEqual(calls, ["/assets/combined-islands/rustok_storefront_bg.wasm", "start"]);
  win.dispatchEvent(new Event("pagehide"));
  assert.deepEqual(calls, ["/assets/combined-islands/rustok_storefront_bg.wasm", "start", "stop"]);
});

test("single buyer loads neither Blog adapter nor combined artifact", async () => {
  const win = browser();
  const loads = [];
  await mountStorefrontBuyer(win, false, async (path) => {
    loads.push(path);
    return {
      default: async (wasm) => loads.push(wasm),
      start_product_buyer_client: () => loads.push("start"),
      stop_product_buyer_client: () => loads.push("stop"),
    };
  });
  assert.deepEqual(loads, ["/assets/product-buyer/rustok_storefront.js", "/assets/product-buyer/rustok_storefront_bg.wasm", "start"]);
});

test("navigation during WASM initialization never calls an uninitialized stop export", async () => {
  const win = browser();
  let started = 0;
  let stopped = 0;
  await assert.rejects(mountStorefrontBuyer(win, true, async () => ({
    default: async () => win.dispatchEvent(new Event("pagehide")),
    start_combined_island_client: () => started++,
    stop_combined_island_client: () => stopped++,
  })));
  assert.equal(started, 0);
  assert.equal(stopped, 0);
});

test("owner replacements preserve the route, fragment and existing history state", () => {
  const win = browser();
  let invalidations = 0;
  win.addEventListener("rustok:storefront:navigation", () => invalidations++);
  const guard = installStorefrontNavigationGuard(win);
  assert.equal(guard.replace("/en/product?quantity=2#details"), true);
  assert.equal(win.location.href, "https://shop.example/en/product?quantity=2#details");
  assert.deepEqual(win.history.state, { retained: true });
  assert.equal(guard.replace("/en/cart#details"), false);
  assert.equal(guard.replace("https://elsewhere.example/en/product#details"), false);
  assert.equal(guard.replace("/en/product?quantity=3#other"), false);
  assert.equal(guard.current(), true);
  assert.equal(invalidations, 0);
  assert.equal(installStorefrontNavigationGuard(win), guard);
});

test("external history changes invalidate synchronously, even on same-URL ABA", () => {
  for (const method of ["pushState", "replaceState"]) {
    const win = browser();
    const guard = installStorefrontNavigationGuard(win);
    let locationWhenInvalidated;
    win.addEventListener("rustok:storefront:navigation", () => { locationWhenInvalidated = win.location.href; });
    win.history[method](null, "", "/en/product?quantity=2#details");
    assert.equal(locationWhenInvalidated, "https://shop.example/en/product?quantity=1#details");
    win.history[method](null, "", "/en/product?quantity=1#details");
    assert.equal(guard.current(), false);
    assert.equal(guard.replace("/en/product?cart_id=stale#details"), false);
    assert.throws(() => installStorefrontNavigationGuard(win));
  }
});

test("popstate, hashchange, missing hooks and unannounced location changes fail closed", () => {
  for (const change of [
    (win) => win.dispatchEvent(new Event("popstate")),
    (win) => win.dispatchEvent(new Event("hashchange")),
    (win) => { win.history.replaceState = () => {}; },
    (win) => { win.location.href = "https://shop.example/en/product?quantity=3#details"; },
  ]) {
    const win = browser();
    const guard = installStorefrontNavigationGuard(win);
    let invalidations = 0;
    win.addEventListener("rustok:storefront:navigation", () => invalidations++);
    change(win);
    assert.equal(guard.current(), false);
    assert.equal(invalidations, 1);
  }
});

test("an unavailable history hook does not install a permissive guard", () => {
  const win = browser();
  const originalReplace = win.history.replaceState;
  Object.defineProperty(win.history, "pushState", { writable: false });
  assert.throws(() => installStorefrontNavigationGuard(win));
  assert.equal(win.__rustokStorefrontNavigation, undefined);
  assert.equal(win.history.replaceState, originalReplace);
});

function pageTransition(type, persisted) {
  const event = new Event(type);
  Object.defineProperty(event, "persisted", { value: persisted });
  return event;
}

test("pagehide retires the mount and a BFCache restoration reloads exactly once", () => {
  const win = browser();
  let reloads = 0;
  let invalidations = 0;
  win.location.reload = () => reloads++;
  win.addEventListener("rustok:storefront:navigation", () => invalidations++);
  const guard = installStorefrontNavigationGuard(win);
  win.dispatchEvent(pageTransition("pageshow", false));
  assert.equal(guard.current(), true);
  assert.equal(reloads, 0);
  win.dispatchEvent(pageTransition("pagehide", true));
  assert.equal(guard.current(), false);
  assert.equal(guard.replace("/en/product?cart_id=old#details"), false);
  win.dispatchEvent(pageTransition("pageshow", true));
  assert.equal(reloads, 1);
  assert.equal(invalidations, 1);
});

test("a persisted pageshow also retires a mount when pagehide was missed", () => {
  const win = browser();
  const guard = installStorefrontNavigationGuard(win);
  let reloads = 0;
  win.location.reload = () => {
    assert.equal(guard.current(), false);
    reloads++;
  };
  win.dispatchEvent(pageTransition("pageshow", true));
  assert.equal(reloads, 1);
});
