import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
const p="crates/modules/rustok-product/";
const d="crates/modules/rustok-distribution/src/product_search";
export const files={
 manifest:p+"ports/Cargo.toml",
 port:p+"ports/src/search_projection.rs",
 pureSearch:"crates/modules/rustok-search/ports/src/lib.rs",
 nativeSearch:"crates/modules/rustok-search/embedded/src/lib.rs",
 runtime:p+"src/runtime.rs",
 owner:p+"src/search_projection.rs",
 consumer:d+".rs",
 deployment:d+"/deployment.rs",
 pilot:d+"/pilot.rs",
 storefront:d+"/storefront.rs",
 server:"apps/server/src/services/search_product_catalog_pilot.rs",
};
export function readSources(){return Object.fromEntries(Object.entries(files).map(([key,file])=>[key,fs.readFileSync(path.join(root,file),"utf8")]))}
const compact=s=>s.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyProductNamedSearchBoundary(s){
 const failures=[];
 const need=(key,marker)=>{if(!compact(s[key]).includes(compact(marker)))failures.push(key+": missing "+marker)};
 const forbid=(key,marker)=>{if(compact(s[key]).includes(compact(marker)))failures.push(key+": forbidden "+marker)};
 for(const marker of ["sea-orm","sqlx","rustok-core","rustok-search-embedded",'features = ["embedded"]'])forbid("manifest",marker);
 need("manifest","rustok-search-ports.workspace = true");
 for(const marker of ["pub struct ProductAxisReadScope","pub struct ProductAxisReadAdmission","pub struct ProductAxisWitness"]) {
   need("pureSearch",marker);forbid("nativeSearch",marker);
 }
 for(const marker of ["pub trait ProductNamedSearchReadPort: Send + Sync","type Transaction: Sync","type ChannelOwner: ?Sized + Sync","pub trait ProductNamedSearchAdmissionPort: Send + Sync","&'tx self","transaction: &'tx Self::Transaction","ProductNamedSearchAdmissionPort<StorageError = Self::StorageError> + 'tx","pub struct ProductChannelSearchCopy"])need("port",marker);
 for(const marker of ["sea_orm::","rustok_core::","CatalogService"])forbid("port",marker);
 need("runtime","pub(crate) fn search_projection_catalog_service");
 need("runtime","pub fn named_search_projection_port");
 need("runtime","self.search_projection_catalog.as_ref()");
 need("owner","impl rustok_product_ports::ProductNamedSearchReadPort for CatalogService");
 need("owner","scope.tenant_id != self.admission.tenant_id || scope.locale != self.admission.locale");
 need("owner","self.admission.transaction");
 need("owner","self.catalog.project_admitted_channel_search_copies(&self.admission, product_ids)");
 for(const key of ["consumer","deployment","pilot","storefront"]) {
   for(const marker of ["CatalogService","search_projection_catalog_service","in_process_product_variant_pricing_reference_port()","in_process_active_identity_transaction_read_port()"])forbid(key,marker);
 }
 need("consumer","catalog.admit_channel_search_in(tx, &*channel, context.clone(), channel_id)");
 need("consumer","admission.resolve_axis_admission(read_scope, &selection, &facets)");
 need("consumer","admission.project_copies(&product_ids)");
 need("consumer","_pricing_reference.is_none()");
 need("consumer","pricing_reference.as_deref().ok_or_else");
 need("consumer","Some(product_reference), region_currency");
 need("consumer","verify_copy_channel(&copy, channel_id, context.channel.as_deref().ok_or_else(invalid)?)");
 need("consumer","verify_copy_commerce_facts(&copy)?");
 need("consumer",'copy.document().payload.get("variant_commerce")');
 const ranked=s.consumer.slice(s.consumer.indexOf("pub async fn search_named_product_catalog("),s.consumer.indexOf("enum CandidateRead"));
 const order=["admission.resolve_axis_admission","MAX_NAMED_PRODUCT_SEARCH_VARIANTS","resolve_admitted_catalog_prices_in","admission.project_copies"];
 let last=-1;for(const marker of order){const at=ranked.indexOf(marker);if(at<=last){failures.push("consumer: ranked proof/budget/quote/projection order");break}last=at}
 need("deployment","extensions.get::<Option<ProductRead>>()");
 need("deployment","ProductCatalogReadRuntime::named_search_projection_port");
 need("deployment","get::<Option<ChannelPort>>()");
 need("server","!extensions.contains::<Option<Channel>>() && !extensions.contains::<Channel>()");
 need("pilot","NamedProductSearchBinding::new(catalog, None)");
 return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 const failures=verifyProductNamedSearchBoundary(readSources());
 if(failures.length){console.error(failures.join("\n"));process.exitCode=1}
 else console.log("Product named Search native contract boundary passed (source only).");
}
