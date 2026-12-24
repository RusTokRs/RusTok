import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyListingProductBoundary} from "./verify-marketplace-listing-product-boundary.mjs";
const sources=readSources();
test("actual Marketplace Listing Product owner boundary",()=>assert.deepEqual(verifyListingProductBoundary(sources),[]));
for(const [key,marker,replacement] of [
  ["contract","response.channel_slug != request.channel_slug","false"],
  ["contract","response.tenant_id != tenant","false"],
  ["owner",".filter(product::Column::TenantId.eq(tenant_id))",""],
  ["owner","status == product::ProductStatus::Active","true"],
  ["owner","published_at.is_some()","true"],
  ["runtime","self.variant_publication_read_port = None;",""],
  ["service","validate_variant_publication_response(&context, &request, proof)","Ok(())"],
  ["service","!proof.published_in_channel","false"],
  ["service",'"master_variant_missing"','"master_variant_available"'],
  ["service","seller.tenant_id != tenant_id || seller.id != response.seller_id","false"],
  ["commands","!publication.published_in_channel","false"],
  ["commands","current.master_variant_id != admitted.master_variant_id","false"],
  ["service","DatabaseBackend::Postgres | DatabaseBackend::MySql => query.lock_exclusive()","DatabaseBackend::Postgres | DatabaseBackend::MySql => query"],
  ["commands","find_listing_for_update(&receipt.transaction","find_listing(&receipt.transaction"],
  ["evented","find_listing_for_update(&receipt.transaction","find_listing(&receipt.transaction"],
  ["lifecycle","find_listing_for_update(&receipt.transaction","find_listing(&receipt.transaction"],
  ["host","runtime.variant_publication_read_port()","None"],
  ["host",".with_product_publication_reader(product_publication_reader)",".with_product_publication_reader(None)"],
]){
  test("rejects "+key+": "+marker,()=>{
    assert.ok(sources[key].includes(marker),"mutation must change source");
    assert.notDeepEqual(verifyListingProductBoundary({...sources,[key]:sources[key].replaceAll(marker,replacement)}),[]);
  });
}
