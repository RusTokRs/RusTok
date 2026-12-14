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
import { installLandingBridge, syncLandingProductActions } from './components/landing-bridge.ts';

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
      if (selector === "[data-fly-island='cart_trigger']" && node.attributes.island === 'cart_trigger') return node;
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
  const initialCandidates = root.querySelectorAll.bind(root);
  root.querySelectorAll = (selector) => selector.includes('data-fly-action') ? [buy] : initialCandidates(selector);
  const navigations = [];
  const view = {
    matchMedia: () => ({ matches: reducedMotion }),
    location: { origin: 'https://example.test', assign: (href) => navigations.push(href) },
    listeners: {},
    addEventListener(name, callback) { this.listeners[name] = callback; },
    dispatchEvent() { return true; },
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
  const enabled = () => modules === "product,cart,commerce";
  if (host === 'next') {
    syncLandingProductActions(root, enabled());
    installLandingBridge(root, {
      isProductEnabled: enabled,
      openCatalog: (query) => navigations.push(query.size ? `${catalogHref}?${query}` : catalogHref),
      openCart() {}, closeCart() {}, toggleCart() {},
      navigate: (href) => navigations.push(href), reportError: (error) => errors.push(error), clearError() {},
    });
  } else {
    runInNewContext(rustBridge, {
      window: view, document, URL, URLSearchParams, TextEncoder,
      MutationObserver: class { observe() {} },
      CustomEvent: class { constructor(type, options) { this.type = type; this.detail = options?.detail; } },
    });
  }
  const click = (href) => {
    link.attributes.href = href;
    const event = {
      target: link, button: 0, defaultPrevented: false,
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
    if (host === 'next') syncLandingProductActions(root, enabled());
    else view.listeners['rustok:storefront:enabled-modules']({ detail: "product" });
  };
  return { click, emit, navigate, navigations, catalogHref, inner, nested, link, buy, changeModules, errors };
}

for (const host of ['next', 'leptos']) {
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
  const document = {
    documentElement: {},
    querySelectorAll(selector) { return selector.includes("cart_count") ? [counter] : []; },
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
});
