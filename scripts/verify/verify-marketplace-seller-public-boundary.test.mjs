import test from "node:test";
import assert from "node:assert/strict";
import {readSources,verifySellerPublicBoundary} from "./verify-marketplace-seller-public-boundary.mjs";
const sources=readSources();
test("actual seller owner contracts",()=>assert.deepEqual(verifySellerPublicBoundary(sources),[]));
for(const [key,old,wrong] of [
  ["manifest","[dependencies]","[dependencies]\nsea-orm.workspace = true"],
  ["pure","operational_read_port: None","operational_read_port: Some(local_provider())"],
  ["revision","proof.tenant_id != tenant_id","false"],
  ["revision","proof.seller_id != seller_id","false"],
  ["revision","proof.revision > i64::MAX as u64","false"],
  ["owner","FOR SHARE NOWAIT",""],
  ["owner","installed.relkind = 'r' AND installed.relpersistence = 'p'","true"],
  ["listingManifest","dep:rustok-marketplace-seller-ports","dep:rustok-marketplace-seller"],
  ["listingService","rustok_marketplace_seller_ports::","rustok_marketplace_seller::"],
  ["listingNative","validate_buyer_seller_revision(tenant_id, seller_id, &seller_proof)","Ok(())"],
  ["listingNative","seller_revision: &NativeMarketplaceSellerBuyerRevisionPort","seller_revision: NativeLocalFactory"],
  ["index","seller_revision.ok_or_else(seller_revision_unavailable)","local_factory()"],
  ["index","lock_buyer_offer_candidates(&source, seller_revision, &context, &request)","lock_buyer_offer_candidates(&source, local_factory(), &context, &request)"],
  ["marketplaceManifest","rustok-marketplace-seller-ports.workspace","rustok-marketplace-seller.workspace"],
  ["adminManifest","rustok-marketplace-seller-ports =","rustok-marketplace-seller ="],
  ["host",".with_operational_read_port(service)",""],
  ["lint","merge_native_identity(&mut owners, slug, spec)","Ok(())"],
]){
  test("reject "+key+": "+old,()=>{
    assert.ok(sources[key].includes(old),"mutation must change source");
    assert.notDeepEqual(verifySellerPublicBoundary({...sources,[key]:sources[key].replaceAll(old,wrong)}),[]);
  });
}
