import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
const seller="crates/modules/rustok-marketplace-seller/";
const listing="crates/modules/rustok-marketplace-listing/";
const distribution="crates/modules/rustok-distribution/";
export const files={
  manifest:seller+"ports/Cargo.toml",
  pure:seller+"ports/src/ports.rs",
  revision:seller+"ports/src/operational.rs",
  owner:seller+"src/buyer_revision.rs",
  listingManifest:listing+"Cargo.toml",
  listingService:listing+"src/service.rs",
  listingBuyer:listing+"src/buyer_seller_match.rs",
  listingNative:listing+"src/buyer_offer_source.rs",
  index:distribution+"src/marketplace_index.rs",
  combined:distribution+"src/commerce_index.rs",
  marketplaceManifest:"crates/modules/rustok-marketplace/Cargo.toml",
  directory:"crates/modules/rustok-marketplace/src/seller_directory.rs",
  adminManifest:seller+"admin/Cargo.toml",
  admin:seller+"admin/src/transport/native_server_adapter.rs",
  host:"apps/server/src/services/commerce_provider_runtime.rs",
  lint:"xtask/src/fba_layout.rs",
};
export function readSources(){
  return Object.fromEntries(Object.entries(files).map(([key,file])=>[key,fs.readFileSync(path.join(root,file),"utf8")]));
}
const compact=s=>s.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifySellerPublicBoundary(s){
  const failures=[];
  const need=(key,source,marker)=>{if(!compact(source).includes(compact(marker)))failures.push(key+": missing "+marker);};
  const forbid=(key,source,marker)=>{if(compact(source).includes(compact(marker)))failures.push(key+": forbidden "+marker);};
  for(const key of ["manifest","pure","revision"]){
    for(const marker of ["sea-orm","sea_orm","rustok-core","rustok_core","MarketplaceSellerService","rustok-events"]){
      forbid(key,s[key],marker);
    }
  }
  need("ports",s.pure,"pub trait MarketplaceSellerReadPort: Send + Sync");
  need("ports",s.pure,"pub trait MarketplaceSellerCommandPort: Send + Sync");
  need("ports",s.pure,"operational_read_port: None");
  need("revision",s.revision,"pub trait MarketplaceSellerBuyerRevisionPort<Tx>: Send + Sync");
  for(const marker of ["proof.tenant_id != tenant_id","proof.seller_id != seller_id","proof.revision == 0","proof.revision > i64::MAX as u64"])need("revision",s.revision,marker);
  for(const marker of ["FOR SHARE NOWAIT","WHERE tenant_id = $1 AND id = $2","installed.relkind = 'r' AND installed.relpersistence = 'p'","validate_buyer_seller_revision(tenant_id, seller_id, &proof)"])need("owner",s.owner,marker);
  const listing=s.listingManifest.split("[dev-dependencies]")[0];
  forbid("Listing",listing,"dep:rustok-marketplace-seller\"");
  forbid("Listing",listing,"rustok-marketplace-seller =");
  need("Listing",listing,"dep:rustok-marketplace-seller-ports");
  for(const key of ["listingService","listingBuyer","listingNative","directory","admin"]){
    forbid(key,s[key],"rustok_marketplace_seller::");
    need(key,s[key],"rustok_marketplace_seller_ports::");
  }
  forbid("Listing native",s.listingNative,"FROM marketplace_sellers");
  forbid("Listing native",s.listingNative,"in_process_marketplace_seller_buyer_revision_port");
  need("Listing native",s.listingNative,"seller_revision: &NativeMarketplaceSellerBuyerRevisionPort");
  need("Listing native",s.listingNative,".lock_buyer_seller_revision(transaction, tenant_id, seller_id)");
  need("Listing native",s.listingNative,"validate_buyer_seller_revision(tenant_id, seller_id, &seller_proof)");
  need("Index",s.index,"listing_source.ok_or_else(listing_source_unavailable)");
  need("Index",s.index,"lock_buyer_offers(&source, &request.context, &request.scope)");
  need("Index",s.index,"validate_buyer_offer_publication(&request.context, &request.scope, &observations)");
  need("Index",s.index,"validate_buyer_offer_candidates(&context, &request, &observations)");
  need("Listing native",s.listingNative,"self.seller_revision.as_ref()");
  need("Index",s.index,"lock_buyer_offer_candidates(&source, &context, &request)");
  need("combined",s.combined,"listing_source, buyer_context, buyer");
  for(const key of ["marketplaceManifest","adminManifest"]){
    forbid(key,s[key],"rustok-marketplace-seller =");
    forbid(key,s[key],"rustok-marketplace-seller.workspace");
    need(key,s[key],"rustok-marketplace-seller-ports");
  }
  forbid("admin",s.admin,"MarketplaceSellerService::new");
  need("admin",s.admin,"MARKETPLACE_SELLER_MODULE_SLUG");
  need("host",s.host,"host.shared_get::<rustok_marketplace_seller_ports::MarketplaceSellerRuntime>()");
  need("host",s.host,".with_operational_read_port(service)");
  need("lint",s.lint,"declared_layout_owners(workspace)");
  need("lint",s.lint,"merge_native_identity(&mut owners, slug, spec)");
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifySellerPublicBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Marketplace Seller portable and native selected boundaries passed (source only).");
}
