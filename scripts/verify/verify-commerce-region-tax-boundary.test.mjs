import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyCommerceRegionTaxBoundary } from "./verify-commerce-region-tax-boundary.mjs";
const source = readSources();
test("actual Commerce Region and Tax boundaries pass", () => assert.deepEqual(verifyCommerceRegionTaxBoundary(source), []));
for (const [key, marker, wrong] of [
  ["manifest", "dep:rustok-region-ports", "dep:rustok-region"],
  ["manifest", "dep:rustok-tax-ports", "dep:rustok-tax"],
  ["runtime", "host.shared_get::<Option<RegionRead>>()", "host.shared_get::<RegionRead>()"],
  ["runtime", "return data.region_read_port.clone()", "return native_owner()"],
  ["runtime", "ctx.data_opt::<rustok_cart::CartShippingRuntime>()", "native_cart_region_tax_policy()"],
  ["context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)", "unsafe_unbounded_read(read)"],
  ["journal", "legacy_checkout.selected_region_read_port()", "rustok_region::RegionService::new(db.clone())"],
  ["fulfillment", "from_host_shipping_option_reader(", "with_shipping_option_read_port("],
  ["dispatch", "shared_get::<Option<Tax>>()", "shared_get::<Tax>()"],
  ["dispatch", "shared_get::<Option<Region>>()", "shared_get::<Region>()"],
  ["host", "shared_get::<Option<Region>>()", "shared_get::<Region>()"],
]) {
  test(`refuses ${key}: ${marker}`, () => {
    assert.ok(source[key].includes(marker), "mutation must target current source");
    assert.notDeepEqual(verifyCommerceRegionTaxBoundary({...source, [key]: source[key].replaceAll(marker, wrong)}), []);
  });
}
