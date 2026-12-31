import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { verifyCartCheckoutSource, CART_CHECKOUT_FILES } from "./lib/cart-checkout-source.mjs";
const root = new URL("../../", import.meta.url);
const baseline = Object.fromEntries(CART_CHECKOUT_FILES.map(file => [file, readFileSync(new URL(file, root), "utf8")]));
const check = (mode, sources = baseline) => verifyCartCheckoutSource({mode, read: file => sources[file]});
function mutate(mode, suffix, before, after) {
  const file = CART_CHECKOUT_FILES.find(file => file.endsWith(suffix));
  assert.ok(baseline[file].includes(before), "mutation anchor is present");
  assert.ok(check(mode, {...baseline, [file]: baseline[file].replace(before, after)}).length > 0);
}
for (const mode of ["admission", "local", "service", "tenant"]) {
  test(`canonical checkout ${mode} source evidence`, () => assert.deepEqual(check(mode), []));
}
test("cannot expose a raw checkout provider again", () =>
  mutate("admission", "/src/ports.rs", "pub fn in_process_cart_storefront_port", "pub fn in_process_cart_checkout_port"));
test("cache proof refuses missing tenant check", () =>
  mutate("tenant", "atomic_checkout_port.rs", "snapshot.cart.tenant_id != tenant_id || snapshot.cart.id != cart_id", "snapshot.cart.id != cart_id"));
test("begin cannot auto-prepare before the handle", () =>
  mutate("admission", "atomic_checkout_port.rs", "Bound Cart must be prepared by the admitted checkout handle", "prepare_bound_cart("));
test("read-only snapshot cannot revert to mutation", () =>
  mutate("local", "checkout_snapshot.rs", ".and_then(snapshot_from_cart)", ".abandon_cart(tenant_id, cart_id)"));
test("atomic diagnostics cannot interpolate owner payload", () =>
  mutate("service", "atomic_checkout_guard.rs", "owner_message_length = error.message.len()", "error = ?error"));

test("portable owner proof rejects removal of exact tenant identity", () =>
  mutate("admission", "/ports/src/atomic_checkout.rs", "snapshot.cart.tenant_id != tenant_id", "false"));
test("staged consumer cannot skip prepared snapshot validation", () =>
  mutate("admission", "/services/staged_checkout.rs", "validate_atomic_checkout_snapshot(&prepared, tenant_id, claimed.cart_id)", "Ok(())"));
test("mounted checkout requires selected admission", () =>
  mutate("admission", "storefront_staged_checkout_runtime.rs", ".selected_cart_checkout_admission()", ".cart_shipping_runtime()"));
