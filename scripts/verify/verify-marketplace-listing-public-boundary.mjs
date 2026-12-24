import fs from "node:fs";
import path from "node:path";
import {fileURLToPath} from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
const listing="crates/modules/rustok-marketplace-listing/";
const marketplace="crates/modules/rustok-marketplace/";
const dist="crates/modules/rustok-distribution/";
const files={
  manifest:listing+"ports/Cargo.toml", pure:listing+"ports/src/ports.rs",
  buyer:listing+"ports/src/buyer.rs", dto:listing+"ports/src/dto.rs",
  owner:listing+"src/buyer_offer_source.rs", ownerManifest:listing+"Cargo.toml",
  rootManifest:marketplace+"Cargo.toml", directory:marketplace+"src/listing_directory.rs",
  adminManifest:listing+"admin/Cargo.toml", admin:listing+"admin/src/transport/native_server_adapter.rs",
  index:dist+"src/marketplace_index.rs", combined:dist+"src/commerce_index.rs",
  host:"apps/server/src/services/commerce_provider_runtime.rs",
};
export const readSources=()=>Object.fromEntries(Object.entries(files).map(([k,v])=>[k,fs.readFileSync(path.join(root,v),"utf8")]));
const compact=s=>s.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyListingPublicBoundary(s){
  const failures=[];
  const need=(k,m)=>{if(!compact(s[k]).includes(compact(m)))failures.push(k+": missing "+m);};
  const forbid=(k,m)=>{if(compact(s[k]).includes(compact(m)))failures.push(k+": forbidden "+m);};
  for(const k of ["manifest","pure","buyer","dto"]){
    for(const m of ["sea-orm","sea_orm","rustok-core","rustok_core","rustok-events","DatabaseTransaction","MarketplaceListingService"])forbid(k,m);
  }
  for(const m of ["pub trait MarketplaceListingReadPort","pub trait MarketplaceListingCommandPort","Arc<dyn MarketplaceListingPorts>"])need("pure",m);
  for(const m of ["pub trait MarketplaceBuyerSellerMatchPort","pub trait MarketplaceBuyerOfferSourcePort<Tx>","transaction: &Tx","row.tenant_id != tenant","row.seller_id != seller_id","row.market_slug != market","row.channel_slug != channel","expected != actual","expected.get(&row.variant_id) != Some(&row.product_id)","!listings.insert(row.listing_id)","!variants.insert(row.variant_id)"])need("buyer",m);
  for(const k of ["rootManifest","adminManifest"]){
    need(k,"rustok-marketplace-listing-ports");
    forbid(k,"rustok-marketplace-listing =");
    forbid(k,"rustok-marketplace-listing.workspace");
  }
  for(const k of ["directory","admin","index","combined"]){
    need(k,"rustok_marketplace_listing_ports::");
    forbid(k,"rustok_marketplace_listing::");
    forbid(k,"MarketplaceListingService::new");
  }
  need("ownerManifest","dep:rustok-marketplace-listing-ports");
  need("owner","impl MarketplaceBuyerOfferSourcePort<DatabaseTransaction>");
  need("owner","self.seller_revision.as_ref()");
  forbid("owner","pub async fn lock_buyer_offers");
  forbid("owner","pub async fn lock_buyer_offer_candidates");
  need("index","listing_source.ok_or_else(listing_source_unavailable)");
  need("index","validate_buyer_offer_publication(&request.context, &request.scope, &observations)");
  need("index","validate_buyer_offer_candidates(&context, &request, &observations)");
  need("index","validate_buyer_offer_candidates(context, request, &observations)");
  need("combined","listing_source, buyer_context, buyer");
  need("host","rustok_marketplace_listing_ports::MarketplaceListingRuntime");
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifyListingPublicBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Marketplace Listing public boundary verified");
}
