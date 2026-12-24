/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';
import { installLandingBridge, registerLandingOwnerSurfaces, syncLandingCommerceActions } from './components/landing-bridge.ts';

const rustBridge = await readFile(new URL('../../../../../crates/modules/rustok-page-builder/storefront/assets/fly-storefront-bridge.js', import.meta.url), 'utf8');

class Element {
  constructor(attributes = {}, parent = null) {
    this.attributes = attributes;
    this.parentElement = parent;
    this.id = attributes.id || '';
    this.nodeType = 1;
    this.listeners = {};
  }
  closest(selector) {
    for (let node = this; node; node = node.parentElement) {
      if (selector.includes('data-fly-page-body') && node.attributes.root) return node;
      if (selector === 'a' && node.attributes.tag === 'a') return node;
      if (selector === '[data-fly-action]' && node.attributes['data-fly-action']) return node;
      if (selector === "[data-fly-island='cart_trigger']" && node.attributes['data-fly-island'] === 'cart_trigger') return node;
    }
    return null;
  }
  contains(element) {
    for (let node = element; node; node = node.parentElement) if (node === this) return true;
    return false;
  }
  getAttribute(name) { return this.attributes[name] ?? null; }
  hasAttribute(name) { return name in this.attributes; }
  toggleAttribute(name, force) {
    if (force) this.attributes[name] = '';
    else delete this.attributes[name];
  }
  addEventListener(name, callback) { this.listeners[name] = callback; }
  removeEventListener(name) { delete this.listeners[name]; }
  querySelectorAll() { return this.candidates || []; }
  scrollIntoView(options) { this.scrolls.push({ ...options }); }
}

globalThis.Element = Element;

function fixture(host, reducedMotion = false, initialModules = "product,cart,commerce") {
  let modules = initialModules;
  const catalogHref = host === 'next' ? '/ru/products' : '/ru/modules/products';
  const wrapper = new Element();
  const marker = new Element({ 'data-fly-host-catalog-href': catalogHref }, wrapper);
  wrapper.querySelector = (selector) =>
    selector === ':scope > [data-fly-host-catalog-href]' ? marker : null;
  const root = new Element({ root: true }, wrapper);
  const errors = [];
  root.dispatchEvent = (event) => {
    if (event.type === "fly:bridge-error") errors.push(event.detail.code);
    return true;
  };
  const link = new Element({ tag: 'a', href: '#inside' }, root);
  const inner = new Element({ id: 'inside' }, root);
  const nestedRoot = new Element({ root: true }, root);
  const nested = new Element({ id: 'nested' }, nestedRoot);
  inner.scrolls = [];
  nested.scrolls = [];
  root.candidates = [inner, nested];
  const buy = new Element({ 'data-fly-action': '{"kind":"emit_event","event":"buy_now"}' }, root);
  const catalog = new Element({ 'data-fly-action': '{"kind":"emit_event","event":"catalog:open"}' }, root);
  const product = new Element({ 'data-fly-action': '{"kind":"emit_event","event":"product:open"}' }, root);
  const openCart = new Element({ 'data-fly-action': '{"kind":"emit_event","event":"cart:open"}' }, root);
  const trigger = new Element({ 'data-fly-island': 'cart_trigger' }, root);
  const count = new Element({ 'data-fly-island': 'cart_count' }, root);
  const provider = new Element({ 'data-fly-island': 'cart_trigger', 'data-fly-action': '{"kind":"provider_action","action":"open"}' }, root);
  const initialCandidates = root.querySelectorAll.bind(root);
  root.querySelectorAll = (selector) => selector.includes('data-fly-action')
    ? [buy, catalog, product, openCart, trigger, count, provider] : initialCandidates(selector);
  const navigations = [];
  const cartEvents = [];
  const view = {
    matchMedia: () => ({ matches: reducedMotion }),
    location: { origin: 'https://example.test', assign: (href) => navigations.push(href) },
    listeners: {},
    addEventListener(name, callback) { this.listeners[name] = callback; },
    dispatchEvent(event) {
      if (["rustok:cart:open", "rustok:cart:close", "rustok:cart:toggle"].includes(event.type)) {
        cartEvents.push(event.type);
        return false;
      }
      return true;
    },
  };
  root.ownerDocument = inner.ownerDocument = nested.ownerDocument = { defaultView: view };
  const head = new Element();
  const meta = { parentElement: head, getAttribute: () => modules };
  const document = {
    head, documentElement: {}, listeners: {},
    querySelectorAll(selector) {
      if (selector.startsWith('meta')) return [meta];
      if (selector === '[data-fly-page-body]') return [root];
      return [];
    },
    addEventListener(name, callback) { this.listeners[name] = callback; },
  };
  document.defaultView = view;
  root.ownerDocument = inner.ownerDocument = nested.ownerDocument = document;
  const productEnabled = () => modules.split(",").includes("product");
  const cartEnabled = () => modules.split(",").includes("cart")
    && (host === "next" || modules.split(",").includes("commerce"));
  if (host === 'next') {
    syncLandingCommerceActions(root, productEnabled(), cartEnabled());
    installLandingBridge(root, {
      isProductEnabled: productEnabled,
      isCartEnabled: cartEnabled,
      openCatalog: (query) => navigations.push(query.size ? `${catalogHref}?${query}` : catalogHref),
      openProduct: (id, query) => navigations.push(`${catalogHref}/${id}?${query}`),
      openCart() { cartEvents.push("rustok:cart:open"); },
      closeCart() { cartEvents.push("rustok:cart:close"); },
      toggleCart() { cartEvents.push("rustok:cart:toggle"); },
      navigate: (href) => navigations.push(href), reportError: (error) => errors.push(error), clearError() {},
    });
  } else {
    runInNewContext(rustBridge, {
      window: view, document, URL, URLSearchParams, TextEncoder,
      MutationObserver: class { observe() {} },
      CustomEvent: class { constructor(type, options) { this.type = type; this.detail = options?.detail; } },
    });
  }
  const click = (href, target = link) => {
    link.attributes.href = href;
    const event = {
      target, button: 0, defaultPrevented: false,
      preventDefault() { this.defaultPrevented = true; },
    };
    (host === 'next' ? root.listeners.click : document.listeners.click)(event);
    return event;
  };
  const emit = (name, payload, kind = 'emit_event', target = link) => {
    const event = { target, detail: { kind, event: name, payload } };
    (host === 'next' ? root.listeners['fly:action'] : view.listeners['fly:action'])(event);
  };
  const navigate = (href) => emit('navigate', { href });
  const changeModules = (value) => {
    modules = value;
    if (host === 'next') syncLandingCommerceActions(root, productEnabled(), cartEnabled());
    else view.listeners['rustok:storefront:enabled-modules']({ detail: "product" });
  };
  return { click, emit, navigate, navigations, catalogHref, inner, nested, link, buy, catalog, product, openCart,
    trigger, count, provider, cartEvents, changeModules, errors, root, document };
}

for (const host of ['next', 'leptos']) {
  test(`${host}: product action uses the active locale and optionally pins a variant without Cart`, () => {
    const f = fixture(host, false, "product");
    const productId = "AAAAAAAA-1111-4111-8111-111111111111";
    const variantId = "BBBBBBBB-2222-4222-8222-222222222222";
    const id = productId.toLowerCase();
    const path = host === "next" ? `${f.catalogHref}/${id}` : f.catalogHref;
    f.emit("product:open", { productId }, "emit_event", f.product);
    f.emit("product:open", { productId, variantId }, "emit_event", f.product);
    f.emit("product:open", { productId, variantId }, "provider_action", f.product);
    assert.deepEqual(f.navigations, [
      `${path}?product_id=${id}`,
      `${path}?product_id=${id}&variant_id=${variantId.toLowerCase()}`,
    ]);
    assert.deepEqual(f.cartEvents, []);
    assert.equal(f.product.hasAttribute("data-fly-host-cart-disabled"), false);

    for (const payload of [
      {}, { productId: "00000000-0000-0000-0000-000000000000" },
      { productId, variantId: null }, { productId, variantId: "/products/another" },
      { productId, href: "/another" }, { productId, quantity: 1 },
    ]) f.emit("product:open", payload, "emit_event", f.product);
    assert.equal(f.navigations.length, 2);
    assert.deepEqual(f.errors, Array(6).fill("product_handoff_invalid"));

    f.changeModules("cart,commerce");
    assert.equal(f.product.hasAttribute("data-fly-host-product-disabled"), true);
    f.emit("product:open", { productId }, "emit_event", f.product);
    assert.equal(f.navigations.length, 2);
  });
  test(`${host}: catalog action ignores authored destinations and provider actions`, () => {
    const { emit, navigations, catalogHref } = fixture(host);
    emit('catalog:open', { href: '/other' }, 'provider_action');
    assert.deepEqual(navigations, []);
    emit('catalog:open', { href: '/other' });
    assert.deepEqual(navigations, [catalogHref]);
  });
  test(`${host}: catalog action projects only valid filters onto the host route`, () => {
    const { emit, navigations, catalogHref, errors } = fixture(host);
    const categoryId = "AAAAAAAA-1111-4111-8111-111111111111";
    emit("catalog:open", { categoryId, search: "  Café & tea  ", href: "/another", page: 9 });
    const expected = new URLSearchParams({ category_id: categoryId.toLowerCase(), search: "Café & tea" });
    assert.deepEqual(navigations, [`${catalogHref}?${expected}`]);
    for (const payload of [
      { categoryId: "bad", search: "tea" },
      { categoryId: "00000000-0000-0000-0000-000000000000" },
      { search: "é".repeat(512) },
      { search: "  " },
      ["tea"],
    ]) {
      emit("catalog:open", payload);
    }
    assert.equal(navigations.length, 1);
    assert.deepEqual(errors, Array(5).fill("catalog_handoff_invalid"));
  });
  test(`${host}: Product controls follow the host projection, not a landing event`, () => {
    const { buy, emit, navigations, catalogHref, changeModules } = fixture(host, false, "cart,commerce");
    const purchase = { buyerHref: "/ru/products/cup", variantId: "11111111-1111-4111-8111-111111111111" };
    assert.equal(buy.hasAttribute("data-fly-host-product-disabled"), true);
    emit("buy_now", purchase, "emit_event", buy);
    emit("catalog:open", {});
    assert.deepEqual(navigations, []);
    changeModules("product,cart,commerce");
    assert.equal(buy.hasAttribute("data-fly-host-product-disabled"), false);
    emit("catalog:open", {});
    assert.deepEqual(navigations, [catalogHref]);
    changeModules("cart,commerce");
    assert.equal(buy.hasAttribute("data-fly-host-product-disabled"), true);
    emit("catalog:open", {});
    assert.deepEqual(navigations, [catalogHref]);
  });
  test(`${host}: disabling Cart hides only Cart-dependent controls and blocks their events`, () => {
    const f = fixture(host, false, "product,commerce");
    const marked = (node) => node.hasAttribute("data-fly-host-cart-disabled");
    for (const control of [f.buy, f.openCart, f.trigger, f.count]) assert.equal(marked(control), true);
    for (const control of [f.catalog, f.provider, f.link]) assert.equal(marked(control), false);
    const purchase = { buyerHref: "/ru/products/cup", variantId: "11111111-1111-4111-8111-111111111111" };
    f.emit("buy_now", purchase, "emit_event", f.buy);
    f.emit("cart:open", {}, "emit_event", f.openCart);
    assert.equal(f.click("#inside", f.trigger).defaultPrevented, true);
    assert.deepEqual(f.cartEvents, []);
    assert.deepEqual(f.navigations, []);
    f.emit("catalog:open", {}, "emit_event", f.catalog);
    assert.deepEqual(f.navigations, [f.catalogHref]);
    f.changeModules("product,cart,commerce");
    for (const control of [f.buy, f.openCart, f.trigger, f.count]) assert.equal(marked(control), false);
    f.emit("open_cart", {}, "emit_event", f.openCart);
    assert.equal(f.click("#inside", f.trigger).defaultPrevented, true);
    assert.deepEqual(f.cartEvents, ["rustok:cart:open", "rustok:cart:toggle"]);
  });
  test(`${host}: only admitted live owner surfaces escape authored fragment interception`, () => {
    const f = fixture(host);
    const forged = new Element({ 'data-rustok-forum-live-workspace': 'true' }, f.root);
    const forgedLink = new Element({ tag: 'a', href: '#inside' }, forged);
    assert.equal(f.click('#inside', forgedLink).defaultPrevented, true);
    assert.equal(f.inner.scrolls.length, 1);

    const owner = new Element({}, f.root);
    owner.ownerDocument = f.document;
    const ownerLink = new Element({ tag: 'a', href: '#owner-reply' }, owner);
    const reply = new Element({ id: 'owner-reply' }, owner);
    reply.ownerDocument = f.document;
    reply.scrolls = [];
    f.root.candidates.push(reply);
    const release = host === 'next'
      ? registerLandingOwnerSurfaces([owner])
      : (f.document[Symbol.for('rustok.fly.owner-surfaces')].set(owner, 1), () => {});
    assert.equal(f.click('#owner-reply', ownerLink).defaultPrevented, false, 'native owner anchor');
    assert.equal(f.click('#owner-reply').defaultPrevented, true, 'author confined to authored DOM');
    f.emit('navigate', { href: '#owner-reply' }, 'emit_event', ownerLink);
    f.emit('navigate', { href: '/unwanted' }, 'emit_event', ownerLink);
    assert.deepEqual(reply.scrolls, []);
    assert.deepEqual(f.navigations, []);
    release();
    if (host === 'next') assert.equal(f.click('#owner-reply', ownerLink).defaultPrevented, true);
  });

  test(`${host}: fragments cannot escape the landing, including missing or malformed targets`, () => {
    const { click, navigate, navigations, inner, nested } = fixture(host);
    for (const fragment of ['#missing', '#nested', '#', '#%']) {
      assert.equal(click(fragment).defaultPrevented, true, fragment);
      navigate(fragment);
    }
    assert.deepEqual(navigations, []);
    assert.deepEqual(inner.scrolls, []);
    assert.deepEqual(nested.scrolls, []);
  });

  for (const reduced of [false, true]) {
    test(`${host}: local fragment links and events honor reduced motion=${reduced}`, () => {
      const { click, navigate, navigations, inner } = fixture(host, reduced);
      assert.equal(click('#%69nside').defaultPrevented, true);
      navigate('#%69nside');
      const behavior = reduced ? 'instant' : 'smooth';
      assert.deepEqual(inner.scrolls, [{ behavior }, { behavior }]);
      assert.deepEqual(navigations, []);
    });
  }

  test(`${host}: an unavailable action cannot expose a fragment to native navigation`, () => {
    const { click, inner, link } = fixture(host);
    link.attributes['data-fly-action'] = '{invalid';
    assert.equal(click('#inside').defaultPrevented, true);
    assert.deepEqual(inner.scrolls, []);
  });

  test(`${host}: non-fragment navigation events keep their existing host routing`, () => {
    const { navigate, navigations } = fixture(host);
    navigate('/shop?tag=1');
    assert.deepEqual(navigations, ['/shop?tag=1']);
  });
}

test('leptos: cached cart observations cannot survive auth or page lifecycle changes', () => {
  const counter = {
    textContent: '',
    attributes: {},
    setAttribute(name, value) { this.attributes[name] = value; },
  };
  let requests = 0;
  let ownerCount = null;
  const window = {
    listeners: {},
    addEventListener(name, callback) { this.listeners[name] = callback; },
    dispatchEvent(event) {
      if (event.type === 'rustok:cart:request-count') {
        requests++;
        if (ownerCount !== null) {
          this.listeners['rustok:cart:updated']({ detail: { count: ownerCount } });
        }
      }
      return true;
    },
  };
  const head = {};
  let modules = "product,cart,commerce";
  const document = {
    head,
    documentElement: {},
    querySelectorAll(selector) {
      if (selector.startsWith("meta")) return [{ parentElement: head, getAttribute: () => modules }];
      return selector.includes("cart_count") ? [counter] : [];
    },
    addEventListener() {},
  };
  runInNewContext(rustBridge, {
    window, document, URL, URLSearchParams,
    MutationObserver: class { observe() {} },
    CustomEvent: class { constructor(type, options) { this.type = type; this.detail = options?.detail; } },
  });
  const publish = (count) => window.listeners['rustok:cart:updated']({ detail: { count } });
  const confirmed = () => counter.attributes['data-fly-cart-count-status'] === 'confirmed';
  assert.equal(counter.textContent, '—');
  assert.equal(requests, 1);

  for (const [name, event] of [
    ['rustok:auth:scope-change', {}],
    ['rustok:storefront:tenant-changed', {}],
    ['storage', { key: 'rustok-auth-scope-change' }],
    ['storage', { key: 'rustok-admin-tenant' }],
    ['storage', { key: null }],
    ['pagehide', {}],
  ]) {
    publish(7);
    assert.equal(confirmed(), true);
    window.listeners[name](event);
    assert.equal(counter.textContent, '—', name);
    assert.equal(confirmed(), false, name);
  }
  publish(9);
  window.listeners.storage({ key: 'unrelated' });
  assert.equal(counter.textContent, '9');
  window.listeners.pageshow({});
  assert.equal(counter.textContent, '—');
  assert.equal(requests, 2);
  ownerCount = 0;
  window.listeners.focus({});
  assert.equal(requests, 3);
  assert.equal(counter.textContent, '0');
  assert.equal(confirmed(), true);
  modules = "product,commerce";
  window.listeners["rustok:storefront:enabled-modules"]({});
  publish(30);
  assert.equal(counter.textContent, "—");
  window.listeners.focus({});
  assert.equal(requests, 3);
});
