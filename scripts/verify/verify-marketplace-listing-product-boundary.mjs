import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const product = "crates/modules/rustok-product/";
const listing = "crates/modules/rustok-marketplace-listing/";
export const files = {
  contract: product + "ports/src/variant_publication.rs",
  owner: product + "src/variant_identity_read_port.rs",
  runtime: product + "src/runtime.rs",
  service: listing + "src/service.rs",
  commands: listing + "src/replay_safe_commands.rs",
  evented: listing + "src/evented_commands.rs",
  lifecycle: listing + "src/lifecycle_event_commands.rs",
  host: "apps/server/src/services/commerce_provider_runtime.rs",
  registry: listing + "contracts/marketplace-listing-fba-registry.json",
};
export function readSources() {
  return Object.fromEntries(Object.entries(files).map(([key,file]) => [key,fs.readFileSync(path.join(root,file),"utf8")]));
}
const compact = value => value.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyListingProductBoundary(s) {
  const failures = [];
  const need = (key,scope,marker) => {
    if (!compact(scope).includes(compact(marker))) failures.push(key + ": missing " + marker);
  };
  const forbid = (key,scope,marker) => {
    if (compact(scope).includes(compact(marker))) failures.push(key + ": forbidden " + marker);
  };
  need("contract",s.contract,"pub trait ProductVariantPublicationReadPort: Send + Sync");
  need("contract",s.contract,"response.tenant_id != tenant");
  need("contract",s.contract,"response.variant_id != request.variant_id");
  need("contract",s.contract,"response.channel_slug != request.channel_slug");
  need("contract",s.contract,"context.channel.as_deref() != Some(request.channel_slug.as_str())");
  for (const forbidden of ["sea_orm","rustok_core","CatalogService"]) forbid("contract",s.contract,forbidden);
  const owner = s.owner.slice(s.owner.indexOf("impl rustok_product_ports::ProductVariantPublicationReadPort"));
  need("owner",owner,".inner_join(product::Entity)");
  need("owner",owner,".filter(product_variant::Column::TenantId.eq(tenant_id))");
  need("owner",owner,".filter(product::Column::TenantId.eq(tenant_id))");
  need("owner",owner,".filter(product_variant::Column::Id.eq(request.variant_id))");
  need("owner",owner,"status == product::ProductStatus::Active");
  need("owner",owner,"published_at.is_some()");
  need("owner",owner,"is_metadata_visible_for_public_channel");
  need("owner",owner,"validate_variant_publication_response(&context, &request, &proof)");
  for (const forbidden of ["rustok_core::events::","get_product_in("]) forbid("owner",owner,forbidden);
  need("runtime",s.runtime,"variant_publication_read_port: None");
  need("runtime",s.runtime,".with_variant_publication_read_port(catalog.clone())");
  need("runtime",s.runtime,"self.variant_identity_read_port = Some(port); self.variant_publication_read_port = None;");
  const observe = s.service.slice(s.service.indexOf("pub(crate) async fn observe_master_publication"),s.service.indexOf("pub fn database"));
  need("service",observe,"self.product_publication_reader.as_deref().ok_or_else(unavailable)");
  need("service",observe,"context.clone().with_channel(channel_slug)");
  need("service",observe,"validate_variant_publication_response(&context, &request, proof)");
  need("eligibility",s.service,"Ok(None) => reasons.push(\"master_variant_missing\".into())");
  need("eligibility",s.service,"proof.product_id != response.master_product_id");
  need("eligibility",s.service,"!proof.published_in_channel");
  need("eligibility",s.service,'Err(_) => reasons.push("master_product_unavailable".into())');
  need("eligibility",s.service,"seller.tenant_id != tenant_id || seller.id != response.seller_id");
  need("eligibility",s.service,"eligible: reasons.is_empty()");
  for (const forbidden of ["rustok_product::","JOIN products","FROM product_variants","CatalogService::new"]) forbid("service",s.service,forbidden);
  const activation = s.commands.slice(s.commands.indexOf("async fn provider_lifecycle_evented"),s.commands.indexOf("struct CreateListingTransactionParams"));
  const replay = activation.indexOf("replay_existing(");
  const observation = activation.indexOf("observe_master_publication(");
  const admit = activation.indexOf("match admit(");
  if(replay<0 || observation<=replay || admit<=observation) failures.push("activation: receipt replay must precede current publication and fresh admission");
  need("activation",activation,"publication.product_id != current.master_product_id");
  need("activation",activation,"!publication.published_in_channel");
  need("activation",s.commands,"current.master_variant_id != admitted.master_variant_id");
  need("Listing lock",s.service,"DatabaseBackend::Postgres | DatabaseBackend::MySql => query.lock_exclusive()");
  for (const key of ["commands","evented","lifecycle"]) {
    need(key,s[key],"find_listing_for_update(&receipt.transaction");
    forbid(key,s[key],"find_listing(&receipt.transaction");
  }
  const start = s.host.indexOf("let runtime = match host",s.host.indexOf('feature = "mod-marketplace_listing",',s.host.indexOf("pub fn attach_commerce_provider_registries")));
  const end = s.host.indexOf('feature = "commerce-marketplace-financial", feature = "mod-payment"',start);
  const host = start >= 0 && end > start ? s.host.slice(start,end) : "";
  need("host",host,".is_some_and(|registry| !registry.contains(\"product\"))");
  need("host",host,".and_then(|runtime| runtime.variant_publication_read_port())");
  need("host",host,".with_product_publication_reader(product_publication_reader)");
  forbid("host",host,"ProductCatalogReadRuntime::in_process");
  need("registry",s.registry,'"port": "ProductVariantPublicationReadPort"');
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifyListingProductBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Marketplace Listing Product publication boundary passed (source only).");
}
