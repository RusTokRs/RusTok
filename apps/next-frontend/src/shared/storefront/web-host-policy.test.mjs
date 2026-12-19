import assert from "node:assert/strict";
import { test } from "node:test";
import { compileTrustedHosts, hostMatchesTrustedList } from "@rustok/next-fluent/utils";
import { storefrontTrustedHostNames } from "./web-binding.ts";

test("multi-Web deployments give Next Fluent exactly the Channels admission hosts", () => {
  const names = storefrontTrustedHostNames({
    RUSTOK_STOREFRONT_WEB_HOSTS: " Shop.Example.test, journal.example.test, shop.example.test ",
    RUSTOK_STOREFRONT_TRUSTED_HOSTS: "single.example.test",
    NEXT_PUBLIC_SITE_URL: "https://other.example.test",
  });
  assert.deepEqual(names, ["shop.example.test", "journal.example.test"]);
  const trusted = compileTrustedHosts(names);
  assert.equal(hostMatchesTrustedList("journal.example.test", "https:", trusted), true);
  assert.equal(hostMatchesTrustedList("other.example.test", "https:", trusted), false);
});

test("single-site deployments can list exact public and proxy authorities at runtime", () => {
  const names = storefrontTrustedHostNames({
    RUSTOK_STOREFRONT_TRUSTED_HOSTS: " shop.example.test, reverse-proxy:3100 ",
    NEXT_PUBLIC_SITE_URL: "https://other.example.test",
  });
  const trusted = compileTrustedHosts(names);
  assert.equal(hostMatchesTrustedList("shop.example.test", "https:", trusted), true);
  assert.equal(hostMatchesTrustedList("reverse-proxy:3100", "http:", trusted), true);
  assert.equal(hostMatchesTrustedList("reverse-proxy:3200", "http:", trusted), false);
});

test("a configured public URL supplies the single-site host, with no implicit fallback", () => {
  assert.deepEqual(storefrontTrustedHostNames({ NEXT_PUBLIC_SITE_URL: "https://shop.example.test:8443" }), ["shop.example.test:8443"]);
  assert.deepEqual(storefrontTrustedHostNames({ NEXT_PUBLIC_STOREFRONT_URL: "https://shop.example.test/" }), ["shop.example.test"]);
  assert.equal(storefrontTrustedHostNames({}), undefined);
});

test("bad or wildcard configuration never falls back to another origin", () => {
  for (const env of [
    { RUSTOK_STOREFRONT_WEB_HOSTS: "shop.example.test,", NEXT_PUBLIC_SITE_URL: "https://shop.example.test" },
    { RUSTOK_STOREFRONT_TRUSTED_HOSTS: "*.example.test" },
    { RUSTOK_STOREFRONT_TRUSTED_HOSTS: "https://shop.example.test" },
    { NEXT_PUBLIC_SITE_URL: "https://*.example.test" },
    { NEXT_PUBLIC_SITE_URL: "https://user@shop.example.test" },
  ]) {
    assert.throws(() => compileTrustedHosts(storefrontTrustedHostNames(env)));
  }
});
