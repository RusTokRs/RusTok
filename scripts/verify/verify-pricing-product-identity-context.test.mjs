// Regression source for the source guard. Maintainer-run only; do not import from the guard.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  readSource,
  sourcePaths,
  verifyPricingProductIdentityContext,
} from "./verify-pricing-product-identity-context.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const baseline = Object.fromEntries(
  Object.entries(sourcePaths).map(([name, relative]) => [
    name,
    readSource(root, relative),
  ]),
);

function changed(name, before, after) {
  assert.ok(
    baseline[name].includes(before),
    `fixture must mutate actual ${name} source`,
  );
  return { ...baseline, [name]: baseline[name].replace(before, after) };
}

test("current selected Product/Pricing source contract", () => {
  assert.deepEqual(verifyPricingProductIdentityContext(baseline), []);
});

test("missing explicit identity tenant scope is rejected", () => {
  const sources = changed(
    "identityTypes",
    "pub tenant_id: Uuid",
    "pub unscoped_id: Uuid",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("response tenant"),
    ),
  );
});

test("SKU response substitution cannot replace exact request correlation", () => {
  const sources = changed(
    "identities",
    "identity.variant_id != *expected",
    "identity.variant_id.is_nil()",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("exact owner response"),
    ),
  );
});

test("local Product reconstruction inside Pricing is rejected", () => {
  const sources = {
    ...baseline,
    service:
      baseline.service +
      "\nfn wrong_owner() { CatalogService::new(db, bus); }\n",
  };
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("reconstruct Product"),
    ),
  );
});

test("dropping a canonical read budget is rejected", () => {
  const sources = changed(
    "read",
    "crate::ports::read_with_deadline(",
    "incorrect_unbounded_read(",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("nine canonical"),
    ),
  );
});

test("durable checkout cannot silently rebuild embedded Product for repricing", () => {
  const sources = changed(
    "resolver",
    "self.pricing.as_deref().ok_or_else(",
    "local_pricing_runtime().as_deref().ok_or_else(",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("durable checkout repricing"),
    ),
  );
});

test("durable checkout must capture the selected Pricing capability", () => {
  const sources = changed(
    "staged",
    "runtime.selected_pricing_read_port()",
    "local_pricing_runtime()",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("staged resolver capability capture"),
    ),
  );
});

test("native payment and shipping retain the host-selected Pricing port", () => {
  for (const [source, label] of [
    ["nativePayment", "native payment preparation"],
    ["nativeShipping", "native shipping repricing"],
  ]) {
    const sources = changed(
      source,
      ".with_host_pricing_read_port(&runtime_ctx)",
      ".with_pricing_read_port(local_pricing_runtime())",
    );
    assert.ok(
      verifyPricingProductIdentityContext(sources).some((failure) => failure.includes(label)),
    );
  }
});

test("module-path factory cannot bypass the admitted Pricing facade", () => {
  const sources = changed(
    "read",
    "PricingService::new_with_product_catalog_read_runtime(\n                db,\n                event_bus,\n                product_runtime,\n            )",
    "PricingService::new(db, event_bus)",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("selected read service dependency"),
    ),
  );
});

test("mounted write facade cannot reconstruct Product instead of using the selected runtime", () => {
  const sources = changed(
    "write",
    "PricingService::new_with_product_catalog_read_runtime(\n                db,\n                event_bus,\n                product_runtime,\n            )",
    "PricingService::new(db, event_bus)",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("selected write service dependency"),
    ),
  );
});

test("presentation cannot promote an unsupported capability to a retry hint", () => {
  assert.ok(baseline.publicError.includes("retryable: owner_retryable"));
  const sources = {
    ...baseline,
    publicError: baseline.publicError
      .split("retryable: owner_retryable")
      .join("retryable: true"),
  };
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("retryability"),
    ),
  );
});

test("native Cart decrement cannot reconstruct embedded Pricing", () => {
  const sources = changed(
    "nativeDecrement",
    "super::buyer_native::selected_cart_workflow",
    "PricingService::new",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("native decrement"),
    ),
  );
});

test("native context cannot substitute an optional Cart locale for the admitted string", () => {
  const sources = changed(
    "nativeCart",
    "scope.request.locale.clone(),",
    "cart.locale_code.clone(),",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("native string caller locale"),
    ),
  );
});

test("global or ID-only Cart must clear a page channel", () => {
  const sources = changed(
    "resolver",
    "context.channel = cart.channel_slug.clone();",
    "context.channel = cart.channel_slug.clone().or(context.channel);",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("Cart channel replaces"),
    ),
  );
});

test("checkout presentation must not promote permanent owner refusals", () => {
  const sources = changed(
    "resolver",
    "PortError::new(error.kind, code, public.message, error.retryable)",
    "PortError::new(error.kind, code, public.message, true)",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("checkout owner retryability"),
    ),
  );
});

test("mounted GraphQL repricing requires selected Pricing argument", () => {
  const sources = changed(
    "typedReprice",
    "pricing_read_port.map(super::cart::contextual_pricing_read_port)",
    "incorrect_local_product_selection(",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("selected port and diagnostics"),
    ),
  );
});

test("region-scoped quote cannot ignore the selected Region owner", () => {
  const sources = changed("read", ".with_region_read_port(region)", ".with_region_read_port(None)");
  assert.ok(verifyPricingProductIdentityContext(sources).some((failure) => failure.includes("selected Region read service dependency")));
});


test("mounted explicit Pricing absence cannot revive a bare legacy provider", () => {
  const sources = changed(
    "checkoutRuntime",
    ".unwrap_or_else(|| host.shared_get::<Arc<dyn PricingReadPort>>())",
    ".flatten().or_else(|| host.shared_get::<Arc<dyn PricingReadPort>>())",
  );
  assert.ok(
    verifyPricingProductIdentityContext(sources).some((failure) =>
      failure.includes("present None must refuse Pricing"),
    ),
  );
});

test("mounted Pricing read and write cannot replace authoritative absence", () => {
  for (const owner of ["PricingReadPort", "PricingWritePort"]) {
    const source = baseline.graphqlRuntime.replace(
      `host.shared_get::<Option<Arc<dyn rustok_pricing_ports::${owner}>>>()\n        .unwrap_or_else(||`,
      `host.shared_get::<Option<Arc<dyn rustok_pricing_ports::${owner}>>>()\n        .flatten().or_else(||`,
    );
    assert.notEqual(source, baseline.graphqlRuntime);
    assert.ok(verifyPricingProductIdentityContext({...baseline, graphqlRuntime: source}).some(f => f.includes("explicit None cannot revive")));
  }
});
test("explicit custom Pricing read cannot silently create a local write owner", () => {
  const sources = changed("host", "if has_read_override {", "if false {");
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("custom read must not synthesize")));
});

test("mounted Product list and detail cannot revive an explicitly absent provider", () => {
  for (const type of ["rustok_product_ports::ProductStorefrontCatalogListRuntime", "Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>"]) {
    const source = baseline.graphqlRuntime.replace(
      `host.shared_get::<Option<${type}>>()\n        .unwrap_or_else(||`,
      `host.shared_get::<Option<${type}>>()\n        .flatten().or_else(||`,
    );
    assert.notEqual(source, baseline.graphqlRuntime);
    assert.ok(verifyPricingProductIdentityContext({...baseline, graphqlRuntime: source}).some(f => f.includes("explicit None cannot revive Product")));
  }
});

test("Pricing Admin may not restore a local Pricing read factory", () => {
  const sources = {...baseline, nativeAdmin: baseline.nativeAdmin + "\nfn wrong_owner() { in_process_pricing_read_port(db, bus, product, channel, region); }"};
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("nativeAdmin: no implicit Pricing owner")));
});
test("Pricing Admin must reject different Product quote identities", () => {
  const sources = changed("nativeAdmin", "item.product_id != product_id", "item.product_id.is_nil()");
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("Pricing Admin quote identity")));
});

test("Pricing Admin must not validate list lifecycle by private storage lookup", () => {
  const sources = {...baseline, nativeAdmin: baseline.nativeAdmin + "\nfn wrong_rule() { app_ctx.db(); }"};
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("may not read Pricing storage")));
});
test("Pricing Admin must retain a bounded command wait", () => {
  const sources = changed("nativeAdmin", "tokio::time::timeout(PRICING_ADMIN_WRITE_DEADLINE, future)", "unbounded(future)");
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("bounded write wait")));
});
test("Pricing Admin must not re-inherit the page channel into a command", () => {
  const sources = changed("nativeAdmin", "context.channel = channel_slug;", "context.channel = context.channel.or(channel_slug);");
  assert.ok(verifyPricingProductIdentityContext(sources).some(f => f.includes("explicit command scope")));
});


test("selected Bundles and Relations commands keep authoritative structural proof", () => {
  for (const [owner, type] of [["bundles", "BundlesWrite"], ["relations", "RelationsWrite"]]) {
    const replaced = changed("graphqlRuntime", `return data.${owner}_write_port.clone();`, `return ctx.data_opt::<${type}>().cloned();`);
    assert.ok(verifyPricingProductIdentityContext(replaced).some(f => f.includes("selected structural owner command is authoritative")));
    const revived = changed("graphqlRuntime",
      `host.shared_get::<Option<${type}>>()\n        .unwrap_or_else(|| host.shared_get::<${type}>())`,
      `host.shared_get::<Option<${type}>>()\n        .flatten().or_else(|| host.shared_get::<${type}>())`);
    assert.ok(verifyPricingProductIdentityContext(revived).some(f => f.includes("explicit None cannot revive a structural owner command")));
  }
  const wrong = {...baseline, graphqlRuntime: baseline.graphqlRuntime + "\ntype Wrong = rustok_product::NativeProductStructuralReferencePort;"};
  assert.ok(verifyPricingProductIdentityContext(wrong).some(f => f.includes("Commerce does not own a Product structural proof")));
});


test("standalone Pricing selects only Channel active identity and no native writes", () => {
  const wrong = changed("standalone", ".with_channel_selection(Some(", ".with_channel_runtime(Some(");
  assert.ok(verifyPricingProductIdentityContext(wrong).some(f => f.includes("standalone Pricing selects only active Channel identity")));
  const root = changed("pricingManifest", '"dep:rustok-channel-embedded"', '"dep:rustok-channel"');
  assert.ok(verifyPricingProductIdentityContext(root).some(f => f.includes("standalone Pricing must not link the Channel runtime")));
  const native = {...baseline, channelNativeManifest: baseline.channelNativeManifest + "\nrustok-channel = { workspace = true }"};
  assert.ok(verifyPricingProductIdentityContext(native).some(f => f.includes("native identity adapter cannot import the Channel runtime")));
  const portable = {...baseline, channelPortsManifest: baseline.channelPortsManifest + "\nrustok-channel-embedded.workspace = true"};
  assert.ok(verifyPricingProductIdentityContext(portable).some(f => f.includes("portable Channel ports cannot import a native adapter")));
});

test("public storefront cannot bypass selected Flex schema reads", () => {
  const sources = changed(
    "productQueries",
    "self.get_product_for_catalog_read(",
    "self.get_product_in(",
  );
  assert.ok(verifyPricingProductIdentityContext(sources).some(
    (failure) => failure.includes("public storefront uses selected Flex"),
  ));
});

test("event composition cannot independently construct Flex schema reader", () => {
  const sources = changed(
    "eventHost",
    "let flex_schema = select_product_flex_schema(",
    "let flex_schema = FlexAttachedFieldReadService::new(",
  );
  assert.ok(verifyPricingProductIdentityContext(sources).some(
    (failure) => failure.includes("no independent host schema factory"),
  ));
});

test("Flex schema read requires caller budget", () => {
  const sources = changed(
    "productProjection",
    "tokio::time::timeout(deadline,",
    "unbounded_call(deadline,",
  );
  assert.ok(verifyPricingProductIdentityContext(sources).some(
    (failure) => failure.includes("bounded Flex schema read"),
  ));
});
