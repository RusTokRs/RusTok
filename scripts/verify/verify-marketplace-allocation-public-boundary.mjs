import fs from "node:fs";
import path from "node:path";
import {fileURLToPath} from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
const base="crates/modules/", allocation=base+"rustok-marketplace-allocation/", commission=base+"rustok-marketplace-commission/", balance=base+"rustok-marketplace-balance/", commerce=base+"rustok-commerce/";
const files={
  manifest:allocation+"ports/Cargo.toml", port:allocation+"ports/src/ports.rs",
  dto:allocation+"ports/src/dto.rs", owner:allocation+"src/ports.rs",
  commissionManifest:commission+"Cargo.toml", commission:commission+"src/service.rs",
  commissionFactory:commission+"src/ports.rs", balanceManifest:balance+"Cargo.toml", balance:balance+"src/ports.rs",
  rootManifest:base+"rustok-marketplace/Cargo.toml", directory:base+"rustok-marketplace/src/allocation_directory.rs",
  commerceManifest:commerce+"Cargo.toml", financial:commerce+"src/services/marketplace_financial_runtime.rs",
  staged:commerce+"src/storefront_staged_checkout_runtime.rs", http:commerce+"src/controllers/store/checkout.rs",
  graphql:commerce+"src/graphql/mutations/checkout.rs", host:"apps/server/src/services/commerce_provider_runtime.rs",
  dispatcher:"apps/server/src/services/module_event_dispatcher.rs",
};
export const readSources=()=>Object.fromEntries(Object.entries(files).map(([k,v])=>[k,fs.readFileSync(path.join(root,v),"utf8")]));
const compact=s=>s.replace(/\s+/g,"").replace(/,\)/g,")");
export function verifyAllocationBoundary(s){
  const failures=[];
  const need=(k,m)=>{if(!compact(s[k]).includes(compact(m)))failures.push(k+": missing "+m);};
  const forbid=(k,m)=>{if(compact(s[k]).includes(compact(m)))failures.push(k+": forbidden "+m);};
  for(const k of ["manifest","port","dto"])for(const m of ["sea-orm","sea_orm","rustok-core","rustok_core","rustok-events","DatabaseConnection","MarketplaceAllocationService"])forbid(k,m);
  for(const m of ["pub trait MarketplaceAllocationReadPort","pub trait MarketplaceAllocationCommandPort","pub struct MarketplaceAllocationRuntime","read: Arc<dyn MarketplaceAllocationReadPort>","command: Arc<dyn MarketplaceAllocationCommandPort>"])need("port",m);
  for(const k of ["commissionManifest","rootManifest","commerceManifest"]){
    const normal=s[k].split("[dev-dependencies]")[0];
    if(!normal.includes("rustok-marketplace-allocation-ports"))failures.push(k+": missing public package");
    if(/rustok-marketplace-allocation\s*=|rustok-marketplace-allocation\.workspace|dep:rustok-marketplace-allocation"/.test(normal))failures.push(k+": allocation owner runtime");
  }
  forbid("balanceManifest","rustok-marketplace-allocation");
  for(const k of ["commission","commissionFactory","balance","directory","staged"]){
    forbid(k,"rustok_marketplace_allocation::");
    forbid(k,"MarketplaceAllocationService::new");
    forbid(k,"in_process_marketplace_allocation_runtime");
  }
  need("commission","rustok_marketplace_allocation_ports::");
  need("commission","!line_ids.insert(allocation.order_line_item_id)");
  need("commission","allocation.tenant_id != tenant_id || allocation.order_id != order_id");
  need("commission","allocation.unit_amount.checked_mul(allocation.quantity)");
  need("commissionFactory","allocation: Arc<dyn rustok_marketplace_allocation_ports::MarketplaceAllocationReadPort>");
  need("balance","commission: Arc<dyn rustok_marketplace_commission_ports::MarketplaceCommissionReadPort>");
  need("directory","rustok_marketplace_allocation_ports::");
  need("financial","pub fn from_selected_ports");
  need("financial","pipeline.with_marketplace_allocation_port(port.clone())");
  need("financial","pipeline.with_marketplace_commission_port(port.clone())");
  need("staged","runtime.selected_marketplace_financial()");
  need("staged","financial.bind_checkout(pipeline)");
  need("http","with_marketplace_financial(Some(runtime.marketplace_financial_runtime.clone()))");
  need("graphql","inputs.shared_get::<crate::MarketplaceFinancialRuntime>()");
  need("host","allocation.read_port()");
  need("host","allocation.command_port()");
  need("host","host.shared_get::<rustok_marketplace_allocation_ports::MarketplaceAllocationRuntime>()");
  need("host","host_financial_override");
  need("host","host.shared_get::<rustok_commerce::MarketplaceFinancialRuntime>()");
  need("dispatcher","ensure_marketplace_financial_runtime");
  return failures;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const failures=verifyAllocationBoundary(readSources());
  if(failures.length){console.error(failures.join("\n"));process.exitCode=1;}
  else console.log("Marketplace Allocation public boundary verified");
}
