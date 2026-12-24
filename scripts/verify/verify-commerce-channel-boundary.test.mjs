import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyCommerceChannelBoundary} from "./verify-commerce-channel-boundary.mjs";
const source=readSources();
test("actual Commerce Channel boundary",()=>assert.deepEqual(verifyCommerceChannelBoundary(source),[]));
for(const [key,marker,wrong] of [
 ["manifest","dep:rustok-channel-ports","dep:rustok-channel"],
 ["routes","rustok_api::tenant_slug::validate_tenant_slug(candidate)","runtime_validator(candidate)"],
 ["tenantPolicy","rustok_api::tenant_slug::validate_tenant_slug(raw)","local_validator(raw)"],
 ["shop","rows.len() != expected.len()","false"],
 ["shop","normalize_shop_segment(&row.segment, locales)","Some(row.segment.clone())"],
 ["checkout","stored_channel_admission: None,","stored_channel_admission: Some(native_owner()),"],
 ["order","stored_channel_admission: None,","stored_channel_admission: Some(native_owner()),"],
 ["plan","stored_channel_admission: None,","stored_channel_admission: Some(native_owner()),"],
 ["journal","legacy_checkout.selected_stored_channel_admission()","None"],
 ["runtime","ctx.data_opt::<Option<Arc<dyn rustok_product_ports::ProductCatalogCommandPort>>>()","native_runtime()"],
 ["channel","host.shared_get::<Option<ActiveChannelRead>>()","host.shared_get::<ActiveChannelRead>()"],
 ["dispatch","Some(active) => runtime.with_active_selection(active)","Some(_) => runtime"],
 ["host","shared_get::<Option<ShopRoutes>>()","shared_get::<ShopRoutes>()"],
 ["blogSeo","get::<Option<Active>>()","get::<Active>()"],
 ["searchAudience","get::<Option<Active>>()","get::<Active>()"],
]){
 test(`refuses ${key}: ${marker}`,()=>{
  assert.ok(source[key].includes(marker));
  assert.notDeepEqual(verifyCommerceChannelBoundary({...source,[key]:source[key].replaceAll(marker,wrong)}),[]);
 });
}
