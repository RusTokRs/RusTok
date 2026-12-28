import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyCommerceProductNativeBoundary} from "./verify-commerce-product-native-boundary.mjs";
const sources=readSources();
test("actual native transaction boundary",()=>assert.deepEqual(verifyCommerceProductNativeBoundary(sources),[]));
for(const [key,marker,wrong] of [
  ["manifest","dep:rustok-product-ports","dep:rustok-product"],
  ["collection","JOIN ({POSTGRES_COLLECTION_CANDIDATE_FACTS}) product","JOIN products product"],
  ["collection","product.product_id = candidate.id::uuid AND product.tenant_id = $1","product.product_id = candidate.id::uuid"],
  ["collection","membership.tenant_id = collection.tenant_id","TRUE"],
  ["collection","rows.len() != scope.len()","false"],
  ["productProjection","installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())","true"],
  ["productProjection","installed.relkind = 'r' AND installed.relpersistence = 'p'","true"],
  ["compensation",".ok_or_else(inventory_unavailable)?",".unwrap()"],
  ["compensation","!items.is_empty() && !inventory.supports_tracked_cancellation()","false"],
  ["inventoryCancellation","release_adopted_checkout_in_tx(txn, &self.events, context, adoption, &self.product)","release_adopted_checkout_in_tx(other_txn, &self.events, context, adoption, &self.product)"],
  ["compensation",".all(|id| pairs.iter().any(|part| part.reservation_id == *id))",".all(|_| true)"],
  ["compensation",".require_no_active_order_line_reservations(txn, context, &all_line_ids)",".require_no_active_order_line_reservations(txn, context, &[])"],
  ["manifest","rustok-inventory.workspace = true","rustok-inventory-ports.workspace = true"],
  ["cancellation","inventory: self.inventory.as_deref()","inventory: local_reference()"],
  ["returns","self.return_restock_port.clone()","in_process_return_restock_port(local_reference(), db.clone(), events)"],
  ["returnCore","admit_fresh_restock(self.return_restock_port.as_deref(), &restock_plan)?","()"],
  ["shipment","inventory: InventoryShipmentNativePort<DatabaseTransaction>","inventory: InventoryShipmentRuntime"],
  ["shipment","None => Arc::new(rustok_fulfillment_ports::UnconfiguredShipmentStockPort)","None => Arc::new(rustok_fulfillment_ports::NoopShipmentStockPort)"],
  ["graphql","host.shared_get::<Option<Reference>>()","host.shared_get::<Reference>()"],
  ["graphql","return data.inventory_cancellation.clone()","return local_reference()"],
  ["http","selected_inventory_cancellation_from_host(runtime)","local_reference(runtime)"],
  ["host","Arc::ptr_eq(&reader, &runtime.read_port())","true"],
  ["host","host.with_shared_value(selected).with_shared_value(legacy)","host.with_shared_value(legacy)"],
  ["host","let host = host.with_shared_value(port.clone());","server.shared_insert(port.clone()); let host = host.with_shared_value(port.clone());"],
]){
  test("rejects "+key+": "+marker,()=>{
    assert.ok(sources[key].includes(marker),"mutation must change source");
    assert.notDeepEqual(verifyCommerceProductNativeBoundary({...sources,[key]:sources[key].replaceAll(marker,wrong)}),[]);
  });
}
