import fs from "node:fs";
import path from "node:path";
import {fileURLToPath} from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
const base="crates/modules/", commission=base+"rustok-marketplace-commission/", balance=base+"rustok-marketplace-balance/", commerce=base+"rustok-commerce/", family=base+"rustok-marketplace/";
const files={
  manifest:commission+"ports/Cargo.toml", port:commission+"ports/src/ports.rs",
  dto:commission+"ports/src/dto.rs", validation:commission+"ports/src/validation.rs",
  owner:commission+"src/ports.rs", balanceManifest:balance+"Cargo.toml", balance:balance+"src/service.rs",
  familyManifest:family+"Cargo.toml", root:family+"src/financial_orchestration.rs", directory:family+"src/commission_directory.rs",
  commerceManifest:commerce+"Cargo.toml", stage:commerce+"src/services/checkout_marketplace_commission.rs",
  allocation:commerce+"src/services/checkout_marketplace_allocation.rs",
  economics:commerce+"src/services/checkout_marketplace_economics.rs", pipeline:commerce+"src/services/checkout_stage_pipeline_owner_ports.rs",
  host:"apps/server/src/services/commerce_provider_runtime.rs",
};
export const readSources=()=>Object.fromEntries(Object.entries(files).map(([k,v])=>[k,fs.readFileSync(path.join(root,v),"utf8")]));
const compact=s=>s.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyCommissionBoundary(s){
  const failures=[];
  const need=(k,m)=>{if(!compact(s[k]).includes(compact(m)))failures.push(k+": missing "+m);};
  const forbid=(k,m)=>{if(compact(s[k]).includes(compact(m)))failures.push(k+": forbidden "+m);};
  for(const k of ["manifest","port","dto","validation"])for(const m of ["sea-orm","sea_orm","rustok-core","rustok_core","rustok-events","DatabaseConnection","MarketplaceCommissionService"])forbid(k,m);
  for(const m of ["pub trait MarketplaceCommissionReadPort","pub trait MarketplaceCommissionCommandPort","pub struct MarketplaceCommissionRuntime","read: Arc<dyn MarketplaceCommissionReadPort>","command: Arc<dyn MarketplaceCommissionCommandPort>"])need("port",m);
  for(const k of ["balanceManifest","familyManifest","commerceManifest"]){
    const normal=s[k].split("[dev-dependencies]")[0];
    if(!normal.includes("rustok-marketplace-commission-ports"))failures.push(k+": missing public package");
    if(/rustok-marketplace-commission\s*=|rustok-marketplace-commission\.workspace|dep:rustok-marketplace-commission"/.test(normal))failures.push(k+": Commission owner runtime");
  }
  for(const k of ["balance","root","directory","stage","economics","pipeline"]){
    need(k,"rustok_marketplace_commission_ports::");
    forbid(k,"rustok_marketplace_commission::");
    forbid(k,"MarketplaceCommissionService::new");
  }
  for(const m of ["row.tenant_id != tenant_id || row.order_id != order_id","!assessment_ids.insert(row.id)","!allocation_ids.insert(row.allocation_id)","!line_ids.insert(row.order_line_item_id)","row.status != MarketplaceCommissionAssessmentStatus::Assessed","row.rule_version <= 0","row.commission_amount.checked_add(row.seller_proceeds_amount)","response.commission_total_amount != totals.commission_total_amount","response.seller_proceeds_total_amount != totals.seller_proceeds_total_amount"])need("validation",m);
  need("balance","validate_commission_assessment_batch(tenant_id, order_id, &assessments)");
  need("root","validate_commission_result(tenant_id, input.order_id, &commission)");
  need("stage","validate_commission_assessment_response(");
  need("allocation","validate_allocation_response(tenant_id, &request, &response)");
  for(const m of ["item.tenant_id != source.tenant_id","item.order_line_item_id != source.order_line_item_id","item.seller_id != source.seller_id","item.listing_id != source.listing_id","item.allocation_total_amount != source.total_amount","allocation_by_id.get(&item.allocation_id)"])need("economics",m);
  need("pipeline","build_marketplace_economics_evidence(tenant_id,");
  need("owner","MarketplaceCommissionRuntime::new(service.clone(), service)");
  need("host","selected_commission.unwrap_or_else");
  need("host","allocation.read_port()");
  need("host","commission.read_port()");
  need("host","commission.command_port()");
  need("host","host.shared_get::<rustok_marketplace_commission_ports::MarketplaceCommissionRuntime>()");
  need("host","host_financial_override");
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifyCommissionBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Marketplace Commission public boundary verified");
}
