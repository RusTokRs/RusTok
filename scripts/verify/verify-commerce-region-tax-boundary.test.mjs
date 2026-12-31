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
  ["runtime", "ctx.data_opt::<Option<SelectedCartPromotion>>()", "native_cart_region_tax_policy()"],
  ["manifest", 'dep:rustok-cart-ports', 'dep:rustok-cart"'],
  ["runtime", "host.shared_get::<Option<SelectedCartStorefront>>()", "host.shared_get::<SelectedCartStorefront>()"],
  ["dispatch", "shared_get::<Option<Storefront>>()", "shared_get::<Storefront>()"],
  ["dispatch", "shared_get::<Option<Promotion>>()", "shared_get::<Promotion>()"],
  ["promotionGraphql", "selected_cart_promotion_from_context(ctx)", "native_cart_promotion(ctx)"],
  ["promotionSsr", "selected_cart_promotion_from_host(app_ctx)", "native_cart_promotion(app_ctx)"],
  ["promotion", "validate_cart_promotion_preview(tenant, &request, &preview)", "Ok(())"],
  ["promotion", "validate_cart_promotion_result(tenant, &request, &cart)", "Ok(())"],
  ["promotion", "error.retryable = false", "error.retryable = true"],
  ["native", "selected_shipping_option_read_from_host(host)", "cart_shipping_runtime_from_host(host)"],
  ["native", "selected_checkout_cart_admission_from_host(host)", "native_cart_admission()"],
  ["restCheckout", "runtime.shipping_option_read_port()", "runtime.cart_shipping_runtime().reader()"],
  ["planner", "shipping_option_read_port: Arc<dyn ShippingOptionReadPort>", "shipping_option_read_port: rustok_cart::CartShippingRuntime"],
  ["journal", "runtime.selected_shipping_option_read_port()", "runtime.cart_shipping_runtime().reader()"],
  ["context", "tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)", "unsafe_unbounded_read(read)"],
  ["journal", "runtime.selected_region_read_port()", "rustok_region::RegionService::new(db.clone())"],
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
