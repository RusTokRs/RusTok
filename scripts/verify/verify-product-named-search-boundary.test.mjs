import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyProductNamedSearchBoundary} from "./verify-product-named-search-boundary.mjs";
const sources=readSources();
test("actual Product named Search contract",()=>assert.deepEqual(verifyProductNamedSearchBoundary(sources),[]));
for(const [key,marker,wrong] of [
 ["manifest","rustok-search-ports.workspace = true",'rustok-search-ports = { workspace = true, features = ["embedded"] }'],
 ["manifest","rustok-search-ports.workspace = true",'rustok-search-ports.workspace = true\nrustok-search-embedded.workspace = true'],
 ["pureSearch","pub struct ProductAxisReadScope","pub struct HiddenAxisScope"],
 ["port","transaction: &'tx Self::Transaction","transaction: &Self::Transaction"],
 ["port","pub trait ProductNamedSearchAdmissionPort: Send + Sync","trait HiddenAdmission"],
 ["runtime","pub(crate) fn search_projection_catalog_service","pub fn search_projection_catalog_service"],
 ["owner","scope.tenant_id != self.admission.tenant_id || scope.locale != self.admission.locale","false"],
 ["consumer","catalog.admit_channel_search_in(","CatalogService::admit_channel_search_in("],
 ["consumer","_pricing_reference.is_none()","false"],
 ["consumer","pricing_reference.as_deref().ok_or_else","local_pricing_reference().ok_or_else"],
 ["consumer","admission.project_copies(&product_ids)","local_catalog.project_copies(&product_ids)"],
 ["consumer","verify_copy_commerce_facts(&copy)?","ignore_copy_facts(&copy)?"],
 ["deployment","extensions.get::<Option<ProductRead>>()","extensions.get::<ProductRead>()"],
 ["deployment","get::<Option<ChannelPort>>()","get::<ChannelPort>()"],
 ["server","!extensions.contains::<Option<Channel>>() && !extensions.contains::<Channel>()","true"],
 ["pilot","NamedProductSearchBinding::new(catalog, None)","NamedProductSearchBinding::new(catalog, local_reference())"],
]){
 test("refuses "+key+": "+marker,()=>{
   assert.ok(sources[key].includes(marker),"mutation targets actual source");
   assert.notDeepEqual(verifyProductNamedSearchBoundary({...sources,[key]:sources[key].replaceAll(marker,wrong)}),[]);
 });
}
