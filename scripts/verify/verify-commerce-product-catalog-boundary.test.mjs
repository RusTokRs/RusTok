import test from "node:test";
import assert from "node:assert/strict";
import {readSources, verifyCommerceProductCatalogBoundary} from "./verify-commerce-product-catalog-boundary.mjs";
const sources = readSources();
test("actual Commerce Product catalog boundary", () => assert.deepEqual(verifyCommerceProductCatalogBoundary(sources), []));
for (const [key, from, to] of [
  ["runtime", "return data.product_catalog_command_port.clone()", "return local_product()"],
  ["runtime", "return selected_product_read_from_host(inputs.host())", "return ProductCatalogReadRuntime::in_process(db, events).read_port()"],
  ["runtime", "ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>>()", "ctx.data_opt::<Arc<dyn rustok_product_ports::ProductCatalogSchemaWritePort>>()"],
  ["runtime", "ctx.data_opt::<Option<List>>()", "ctx.data_opt::<List>()"],
  ["http", 'MissingHostDependency("ProductCatalogCommandPort")', 'MissingHostDependency("ProductCatalogCommandRuntime")'],
  ["checkout", "crate::graphql_runtime::selected_product_read_from_host(", "ProductCatalogReadRuntime::in_process("],
  ["journal", "runtime.selected_product_catalog_read_port()", "local_product_port()"],
  ["journal", "inventory.availability_port()", "local_inventory_port()"],
  ["journal", "let reservation_port = inventory.reservation_port()", "let reservation_port = inventory.availability_port()"],
  ["checkoutCatalog", "channel_visibility::is_metadata_visible_for_public_channel", "services::catalog::helpers::is_metadata_visible_for_public_channel"],
  ["host", "host.shared_get::<Option<T>>()", "Some(fallback.clone())"],
  ["host", "if !selected {", "if selected {"],
  ["parser", "pub trait StorefrontProductListQueryInputExt", "pub trait LocalInputExt"],
  ["media", "use rustok_product_ports::{", "use rustok_product::{"],
  ["productCatalog", "selected_product_storefront_list_port(ctx)", "local_catalog_list(ctx)"],
]) {
  test("refuses " + key + ": " + from, () => {
    assert.ok(sources[key].includes(from), "mutation targets actual source");
    assert.notDeepEqual(verifyCommerceProductCatalogBoundary({...sources, [key]: sources[key].replaceAll(from, to)}), []);
  });
}
