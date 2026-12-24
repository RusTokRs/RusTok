import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyCommissionBoundary} from "./verify-marketplace-commission-public-boundary.mjs";
const sources=readSources();
test("actual selected Commission boundary",()=>assert.deepEqual(verifyCommissionBoundary(sources),[]));
for(const [key,old,wrong] of [
  ["manifest","[dependencies]","[dependencies]\nsea-orm.workspace = true"],
  ["balanceManifest","dep:rustok-marketplace-commission-ports","dep:rustok-marketplace-commission"],
  ["commerceManifest","dep:rustok-marketplace-commission-ports","dep:rustok-marketplace-commission"],
  ["familyManifest","rustok-marketplace-commission-ports.workspace","rustok-marketplace-commission.workspace"],
  ["validation","row.tenant_id != tenant_id","false"],
  ["validation","row.order_id != order_id","false"],
  ["validation","!assessment_ids.insert(row.id)","false"],
  ["validation","!allocation_ids.insert(row.allocation_id)","false"],
  ["validation","!line_ids.insert(row.order_line_item_id)","false"],
  ["validation","row.rule_version <= 0","false"],
  ["validation","response.commission_total_amount != totals.commission_total_amount","false"],
  ["validation","response.seller_proceeds_total_amount != totals.seller_proceeds_total_amount","false"],
  ["balance","validate_commission_assessment_batch(tenant_id, order_id, &assessments)","Ok(())"],
  ["root","validate_commission_result(tenant_id, input.order_id, &commission)","Ok(())"],
  ["allocation","validate_allocation_response(tenant_id, &request, &response)","Ok(())"],
  ["economics","item.tenant_id != source.tenant_id","false"],
  ["economics","item.order_line_item_id != source.order_line_item_id","false"],
  ["economics","item.seller_id != source.seller_id","false"],
  ["economics","item.listing_id != source.listing_id","false"],
  ["economics","item.allocation_total_amount != source.total_amount","false"],
  ["host","commission.read_port()","local_read()"],
  ["host","commission.command_port()","local_command()"],
  ["host","selected_commission.unwrap_or_else","local_factory()"],
]){
  test("reject "+key+": "+old,()=>{
    assert.ok(sources[key].includes(old),"mutation must change source");
    assert.notDeepEqual(verifyCommissionBoundary({...sources,[key]:sources[key].replaceAll(old,wrong)}),[]);
  });
}
