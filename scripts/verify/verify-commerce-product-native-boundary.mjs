import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const c = "crates/modules/rustok-commerce/";
export const files = {
  manifest: c + "Cargo.toml",
  collection: c + "src/collection_membership.rs",
  productProjection: "crates/modules/rustok-product/ports/src/postgres_projection.rs",
  compensation: c + "src/services/checkout_inventory_order_cancellation.rs",
  inventoryContract: "crates/modules/rustok-inventory/ports/src/lib.rs",
  inventoryCancellation: "crates/modules/rustok-inventory/src/reservation_cancellation.rs",
  cancellation: c + "src/services/order_cancellation.rs",
  returns: c + "src/services/return_completion_recovery.rs",
  returnCore: c + "src/services/return_completion_orchestration.rs",
  shipment: c + "src/services/shipment_stock.rs",
  graphql: c + "src/graphql_runtime.rs",
  fulfillment: c + "src/graphql_runtime/fulfillment_commands.rs",
  http: c + "src/controllers/mod.rs",
  host: "apps/server/src/services/commerce_provider_runtime.rs",
};
export function readSources() {
  return Object.fromEntries(Object.entries(files).map(([key,file]) => [key,fs.readFileSync(path.join(root,file),"utf8")]));
}
const compact = value => value.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyCommerceProductNativeBoundary(s) {
  const failures=[];
  const need=(key,source,marker)=>{
    if (!compact(source).includes(compact(marker))) failures.push(key+": missing "+marker);
  };
  const forbid=(key,source,marker)=>{
    if (compact(source).includes(compact(marker))) failures.push(key+": forbidden "+marker);
  };
  const manifest=s.manifest.split("[dev-dependencies]")[0];
  forbid("manifest",manifest,'dep:rustok-product"');
  forbid("manifest",manifest,"rustok-product =");
  need("manifest",manifest,"dep:rustok-product-ports");
  // A non-serving native comparison still consumes the Product owner's
  // declared read-only relation in one statement, not its private tables.
  need("collection",s.collection,"rustok_product_ports::postgres_projection::POSTGRES_COLLECTION_CANDIDATE_FACTS");
  need("collection",s.collection,"JOIN ({POSTGRES_COLLECTION_CANDIDATE_FACTS}) product");
  need("collection",s.collection,"product.product_id = candidate.id::uuid AND product.tenant_id = $1");
  need("collection",s.collection,"membership.tenant_id = collection.tenant_id");
  need("collection",s.collection,"rows.len() != scope.len()");
  forbid("collection",s.collection,"JOIN products");
  forbid("collection",s.collection,"FROM products");
  need("Product projection",s.productProjection,"SELECT tenant_id, id AS product_id, primary_category_id, product_type");
  need("Product projection",s.productProjection,"installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())");
  need("Product projection",s.productProjection,"installed.relkind = 'r' AND installed.relpersistence = 'p'");
  need("dev fixture",s.manifest.split("[dev-dependencies]")[1]??"","rustok-product.workspace = true");
  for(const key of ["compensation","cancellation","returns","returnCore","shipment","fulfillment"]) {
    const prod=s[key].split("#[cfg(test)]")[0];
    for(const marker of ["rustok_product::","embedded_inventory_transaction_reference(","embedded_inventory_product_reference("]) forbid(key,prod,marker);
  }
  forbid("manifest",manifest,'dep:rustok-inventory"');
  forbid("manifest",manifest,"rustok-inventory =");
  need("dev fixture",s.manifest.split("[dev-dependencies]")[1]??"","rustok-inventory.workspace = true");
  forbid("compensation",s.compensation,"rustok_inventory::");
  forbid("cancellation",s.cancellation,"rustok_inventory::");
  need("compensation",s.compensation,"inventory: Option<InventoryCheckoutCancellationNativePort<DatabaseTransaction>>");
  need("compensation",s.compensation,"let inventory = self.inventory.as_deref().ok_or_else(inventory_unavailable)?");
  need("compensation",s.compensation,"Some(&cart_bound), started, inventory");
  need("compensation",s.compensation,"!items.is_empty() && !inventory.supports_tracked_cancellation()");
  need("compensation",s.compensation,"inventory.require_no_active_order_line_reservations(txn, context, &all_line_ids)");
  need("cancellation",s.cancellation,"plan_checkout_cancellation(&self.db, &order, self.inventory.as_deref())");
  need("cancellation",s.cancellation,"inventory: self.inventory.as_deref()");
  need("Inventory contract",s.inventoryContract,"pub trait InventoryCheckoutCancellationTransactionPort: Send + Sync");
  need("Inventory contract",s.inventoryContract,"type Transaction: Sync");
  need("Inventory owner",s.inventoryCancellation,"release_adopted_checkout_in_tx(txn, &self.events, context, adoption, &self.product)");
  need("Inventory owner",s.inventoryCancellation,"verify_checkout_adoptions_in_tx(txn, context, adoption, &self.product)");
  need("Inventory owner",s.inventoryCancellation,"require_no_active_order_line_reservations(txn, context, order_line_ids)");
  need("compensation",s.compensation,"inventory.release_adopted_checkout_in_tx(txn, &context, request)");
  need("compensation",s.compensation,"inventory.release_compensating_checkout_in_tx(txn, &context, request, cart_bound)");
  need("compensation",s.compensation,".all(|id| pairs.iter().any(|part| part.reservation_id == *id))");
  const release=s.compensation.slice(s.compensation.indexOf("async fn release_and_checkpoint_in_tx("));
  if(compact(release).indexOf("inventory.require_no_active_order_line_reservations(")<0 ||
    compact(release).indexOf(".require_no_active_order_line_reservations(")>compact(release).indexOf("forrowinrows{"))
    failures.push("compensation: residual allocation proof must precede journal CAS");
  const cancellation=s.cancellation.slice(s.cancellation.indexOf("pub async fn cancel("));
  if(compact(cancellation).indexOf("plan_checkout_cancellation(")>compact(cancellation).indexOf("self.cancel_fulfillments("))
    failures.push("cancellation: selected tracked admission must precede external effects");
  forbid("return",s.returns,"in_process_return_restock_port");
  need("return",s.returns,"self.return_restock_port.clone()");
  need("return",s.host,"rustok_inventory::return_restock::in_process_return_restock_port(");
  need("return",s.graphql,"selected_return_restock_from_context(ctx)");
  need("return",s.http,"selected_return_restock_from_host(runtime)");
  const preflight=s.returnCore.indexOf("admit_fresh_restock(self.return_restock_port.as_deref(), &restock_plan)?");
  if(preflight<0 || preflight>s.returnCore.indexOf("let CompleteReturnResolutionInput {",s.returnCore.indexOf("async fn execute_claimed(")))failures.push("return: tracked native admission must precede refund/order change");
  forbid("shipment",s.shipment,"InventoryShipmentRuntime::in_process");
  need("shipment",s.shipment,"inventory: InventoryShipmentNativePort<DatabaseTransaction>");
  need("shipment",s.shipment,"None => Arc::new(rustok_fulfillment_ports::UnconfiguredShipmentStockPort)");
  need("shipment",s.host,"rustok_inventory::shipment_stock::in_process_inventory_shipment_port(");
  need("shipment",s.host,"if preparation_only { return None; }");
  need("shipment",s.shipment,"inventory: self.inventory.clone()");
  need("shipment",s.shipment,".apply_in_tx(txn, &context, &self.batch, self.action)");
  need("GraphQL",s.graphql,"host.shared_get::<Option<Reference>>()");
  need("GraphQL",s.graphql,"return data.inventory_cancellation.clone()");
  need("GraphQL",s.graphql,"return selected_inventory_cancellation_from_host(inputs.host())");
  need("GraphQL",s.graphql,"ctx.data_opt::<Option<Reference>>()");
  need("HTTP",s.http,"selected_inventory_cancellation_from_host(runtime)");
  need("fulfillment",s.host,"rustok_commerce::inventory_shipment_stock_port(reads.order_read_port(), inventory)");
  need("fulfillment",s.fulfillment,"host.shared_get::<Option<Lifecycle>>()");
  need("host",s.host,"host.shared_get::<Option<Reference>>()");
  need("host",s.host,"Arc::ptr_eq(&reader, &runtime.read_port())");
  need("host",s.host,"host.with_shared_value(selected).with_shared_value(legacy)");
  const compensation=s.host.slice(s.host.indexOf("type Compensation = std::sync::Arc<dyn rustok_order::CheckoutOrderCompensationPort>"),s.host.indexOf("type Checkout = rustok_inventory_ports::InventoryCheckoutPorts;"));
  need("host",s.host,"host.shared_get::<Option<Cancellation>>()");
  need("host",s.host,"rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(");
  need("host",compensation,"shared_get::<Option<rustok_inventory_ports::InventoryCheckoutCancellationNativePort<sea_orm::DatabaseTransaction>>>()");
  need("host",compensation,"server.db_clone(), events, inventory_cancellation");
  forbid("host",compensation,"server.shared_insert(port.clone())");
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifyCommerceProductNativeBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Commerce Product native transaction boundary passed (source only).");
}
