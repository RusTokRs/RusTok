import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { collectModuleSlugs, OWNER_MANIFESTS } from "./verify-translation-surface-registry.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const readManifest = name => ({ name, source: readFileSync(path.join(root, name), "utf8") });
const manifest = (name, lines, settings = "") => ({
  name, source: `[modules]\n${lines}\n[settings]\n${settings}\n`,
});

test("global registry recognizes opt-in Marketplace without changing default or Content", () => {
  const expected = ["marketplace_seller", "marketplace_listing"];
  const selected = collectModuleSlugs(OWNER_MANIFESTS.map(readManifest));
  for (const slug of expected) {
    assert.equal(selected.has(slug), true);
    assert.equal(collectModuleSlugs([readManifest("modules.toml")]).has(slug), false);
    assert.equal(collectModuleSlugs([readManifest("modules.content.toml")]).has(slug), false);
  }
  assert.equal(selected.has("unregistered_translation_owner"), false);
});
test("profile ownership union reads module declarations rather than settings or comments", () => {
  const owners = collectModuleSlugs([
    manifest("a", 'auth = { crate = "rustok-auth" }\n# fake = { crate = "fake" }', 'fake = { crate = "fake" }'),
    manifest("b", 'auth = { crate = "rustok-auth" }\nshop = { crate = "rustok-shop" }'),
  ]);
  assert.deepEqual([...owners].sort(), ["auth", "shop"]);
});
test("duplicate declarations within a profile fail closed", () => {
  assert.throws(() => collectModuleSlugs([
    manifest("a", 'auth = { crate = "rustok-auth" }\nauth = { crate = "rustok-auth" }'),
  ]), /duplicate module auth/);
});
test("conflicting crate identities across profiles fail closed", () => {
  assert.throws(() => collectModuleSlugs([
    manifest("a", 'auth = { crate = "rustok-auth" }'),
    manifest("b", 'auth = { crate = "other-auth" }'),
  ]), /conflicting crate identities/);
});
test("malformed or missing composition sections fail closed", () => {
  assert.throws(() => collectModuleSlugs([{ name: "broken", source: '[settings]\n' }]), /expected/);
  assert.throws(() => collectModuleSlugs([manifest("broken", 'auth = { source = "path" }')]), /missing crate identity/);
});
