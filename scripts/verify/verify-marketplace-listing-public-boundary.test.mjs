import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifyListingPublicBoundary} from "./verify-marketplace-listing-public-boundary.mjs";
const sources=readSources();
test("actual public Listing boundary",()=>assert.deepEqual(verifyListingPublicBoundary(sources),[]));
for(const [key,old,wrong] of [
  ["manifest","[dependencies]","[dependencies]\nsea-orm.workspace = true"],
  ["rootManifest","rustok-marketplace-listing-ports.workspace","rustok-marketplace-listing.workspace"],
  ["adminManifest","rustok-marketplace-listing-ports =","rustok-marketplace-listing ="],
  ["buyer","row.tenant_id != tenant","false"],
  ["buyer","row.seller_id != seller_id","false"],
  ["buyer","row.market_slug != market","false"],
  ["buyer","row.channel_slug != channel","false"],
  ["buyer","expected != actual","false"],
  ["buyer","expected.get(&row.variant_id) != Some(&row.product_id)","false"],
  ["buyer","!listings.insert(row.listing_id)","false"],
  ["buyer","!variants.insert(row.variant_id)","false"],
  ["owner","self.seller_revision.as_ref()","local_seller()"],
  ["index","validate_buyer_offer_publication(&request.context, &request.scope, &observations)","Ok(())"],
  ["index","validate_buyer_offer_candidates(&context, &request, &observations)","Ok(())"],
  ["index","validate_buyer_offer_candidates(context, request, &observations)","Ok(())"],
  ["host","rustok_marketplace_listing_ports::MarketplaceListingRuntime","rustok_marketplace_listing::MarketplaceListingRuntime"],
]){
  test("reject "+key+": "+old,()=>{
    const exact=sources[key].includes(old);
    assert.ok(exact,"mutation must change source");
    assert.notDeepEqual(verifyListingPublicBoundary({...sources,[key]:sources[key].replaceAll(old,wrong)}),[]);
  });
}
