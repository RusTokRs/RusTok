import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyAllocationBoundary} from "./verify-marketplace-allocation-public-boundary.mjs";
const sources=readSources();
test("actual selected Allocation boundary",()=>assert.deepEqual(verifyAllocationBoundary(sources),[]));
for(const [key,old,wrong] of [
  ["manifest","[dependencies]","[dependencies]\nsea-orm.workspace = true"],
  ["commerceManifest","dep:rustok-marketplace-allocation-ports","dep:rustok-marketplace-allocation"],
  ["commissionManifest","dep:rustok-marketplace-allocation-ports","dep:rustok-marketplace-allocation"],
  ["rootManifest","rustok-marketplace-allocation-ports.workspace","rustok-marketplace-allocation.workspace"],
  ["balanceManifest","[dependencies]","[dependencies]\nrustok-marketplace-allocation.workspace = true"],
  ["commission","!line_ids.insert(allocation.order_line_item_id)","false"],
  ["commission","allocation.tenant_id != tenant_id || allocation.order_id != order_id","false"],
  ["commission","allocation.unit_amount.checked_mul(allocation.quantity)","Some(0)"],
  ["staged","financial.bind_checkout(pipeline)","pipeline"],
  ["http","with_marketplace_financial(Some(runtime.marketplace_financial_runtime.clone()))","with_marketplace_financial(None)"],
  ["graphql","inputs.shared_get::<crate::MarketplaceFinancialRuntime>()","None"],
  ["host","allocation.read_port()","local_read()"],
  ["host","allocation.command_port()","local_command()"],
  ["host","host_financial_override","false"],
  ["dispatcher","ensure_marketplace_financial_runtime","local_financial_factory"],
]){
  test("reject "+key+": "+old,()=>{
    assert.ok(sources[key].includes(old),"mutation must change source");
    assert.notDeepEqual(verifyAllocationBoundary({...sources,[key]:sources[key].replaceAll(old,wrong)}),[]);
  });
}
