import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyCommercePricingBoundary } from "./verify-commerce-pricing-boundary.mjs";

const source = readSources();
test("actual Commerce Pricing boundary", () => assert.deepEqual(verifyCommercePricingBoundary(source), []));
for (const [key, marker, replacement] of [
  ["manifest", "dep:rustok-pricing-ports", "dep:rustok-pricing"],
  ["ports", "rustok-product-ports.workspace = true", "sea-orm.workspace = true"],
  ["runtime", "ctx.data_opt::<Option<PricingRead>>()", "ctx.data_opt::<PricingRead>()"],
  ["runtime", "ctx.data_opt::<Option<PricingWrite>>()", "ctx.data_opt::<PricingWrite>()"],
  ["runtime", "return data.pricing_read_port.clone()", "return local_pricing()"],
  ["runtime", "return data.pricing_write_port.clone()", "return local_pricing()"],
  ["runtime", "return selected_pricing_read_from_host(inputs.host())", "return local_pricing()"],
  ["runtime", "return selected_pricing_write_from_host(inputs.host())", "return local_pricing()"],
  ["runtime", "ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()", "ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>()"],
  ["runtime", "return selected_product_read_from_host(inputs.host())", "return in_process_product_pricing_port(db);"],
  ["queryShim", "selected_pricing_read_port(ctx)", "in_process_pricing_read_port(db)"],
  ["http", "pricing_read_port: crate::graphql_runtime::selected_pricing_read_from_host(runtime)", "pricing_read_port: Some(in_process_pricing_read_port(db))"],
]) {
  test(`refuses ${key}: ${marker}`, () => {
    assert.ok(source[key].includes(marker), "mutation targets actual source");
    assert.notDeepEqual(verifyCommercePricingBoundary({
      ...source,
      [key]: source[key].replaceAll(marker, replacement),
    }), []);
  });
}
