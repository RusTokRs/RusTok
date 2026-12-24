#!/usr/bin/env node
// Pricing command guarantees: shared owner receipt, locked state comparison,
// and an exact Price List policy event (never a fabricated base-price event).
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),"../..");
export const files={
  write:"crates/modules/rustok-pricing/src/ports/write.rs",
  owner:"crates/modules/rustok-pricing/src/services/pricing/commands.rs",
  dto:"crates/modules/rustok-pricing/ports/src/dto.rs",
  key:"crates/modules/rustok-pricing/ports/src/key.rs",
  graphql:"crates/modules/rustok-commerce/src/graphql/mutations/pricing.rs",
  events:"crates/libs/rustok-events/src/price_list_policy.rs",
  registry:"crates/libs/rustok-events/src/lib.rs",
  index:"crates/modules/rustok-pricing/src/index_projection.rs",
};
export const readSources=()=>Object.fromEntries(Object.entries(files).map(([name,file])=>[name,fs.readFileSync(path.join(root,file),"utf8")]));
export function verifyPricingCommandReceipts(s) {
  const errors=[];
  const need=(source,marker,label)=>{if(!source.includes(marker)) errors.push(label+": missing "+marker)};
  const forbid=(source,marker,label)=>{if(source.includes(marker)) errors.push(label+": forbidden "+marker)};
  const slice=(source,start,end)=>{const a=source.indexOf(start),b=source.indexOf(end,a+start.length);if(a<0||b<0){errors.push("missing boundary "+start+" / "+end);return "";}return source.slice(a,b)};
  const before=(source,a,b,label)=>{if(source.indexOf(a)<0||source.indexOf(b)<0||source.indexOf(a)>=source.indexOf(b))errors.push(label+": wrong order "+a+" / "+b)};
  for(const marker of ["PortCallPolicy::write()", "idempotency::observe_receipt", "ReceiptObservation::Completed", "idempotency::admit(", "Admission::Replay", "idempotency::complete(&txn, lease, &value)", "idempotency::release_retryable(&self.db, lease, &public)", "idempotency::fail(&self.db, lease, &public)", "txn.rollback().await", "txn.commit().await", "tokio::time::timeout"])need(s.write,marker,"receipt");
  before(s.write,"idempotency::complete(&txn, lease, &value)","txn.commit().await","atomic receipt");
  const failure=slice(s.write,"let public = pricing_error_to_port_error","Err(public)");
  before(failure,"txn.rollback().await","idempotency::release_retryable","rollback first");
  before(failure,"txn.rollback().await","idempotency::fail","rollback first");
  for(const marker of ["ExpectedPriceState", "ExpectedPriceListState", "expected_price: Option<ExpectedPriceState>", "expected_list: Option<ExpectedPriceListState>"])need(s.dto,marker,"portable CAS");
  const price=slice(s.owner,"async fn write_scoped_price_tier_in_tx","/// Set multiple prices");
  before(price,"load_variant_for_update_in_tx","verify_expected_price(existing.as_ref(), expected)","locked price CAS");
  before(price,"verify_expected_price(existing.as_ref(), expected)","price_active.update(txn)","CAS before mutation");
  const scope=slice(s.owner,"async fn set_price_list_scope_in_tx","pub async fn apply_percentage_discount");
  before(scope,"resolve_active_price_list_tx","verify_expected_list","list CAS");
  before(scope,"read_variant_parents_in_tx","active_price_list.update(txn)","prove all affected SKU tenants");
  forbid(scope,"lock_variant_for_pricing_in_tx","no inverse SKU lock");
  forbid(scope,"DomainEvent::PriceUpdated","not base price");
  need(scope,"PriceListPolicyEvent::ScopeChanged","scope fact");
  const rule=slice(s.owner,"async fn write_price_list_percentage_rule_in_tx","pub async fn set_price_list_percentage_rule_projection");
  before(rule,"resolve_active_price_list_tx","verify_expected_list","locked rule CAS");
  before(rule,"verify_expected_list","active.update(txn)","CAS before rule write");
  need(rule,"PriceListPolicyEvent::RuleChanged","rule fact");
  need(s.owner,"self.event_bus","policy publisher");
  need(s.owner,".publish_contract_in_tx(","typed policy publisher");
  for(const marker of ["pricing.price_list.scope_changed","pricing.price_list.rule_changed","validate_not_nil_uuid"])need(s.events,marker,"event");
  need(s.registry,".chain(PRICE_LIST_POLICY_EVENT_SCHEMAS.iter())","event registry");
  const context=slice(s.graphql,"fn pricing_write_port_context","fn pricing_port_graphql_error");
  for(const marker of ["caller_key: Option<String>", "Uuid::new_v4()", "scoped_caller_idempotency_key", ".with_idempotency_key(key)"])need(context,marker,"GraphQL explicit replay/legacy fresh identity");
  forbid(context,"with_idempotency_key(correlation_id)","no deterministic aggregate key");
  const graphqlWrite=slice(s.graphql,"async fn pricing_write_graphql_call","fn admin_cart_promotion_request");
  need(graphqlWrite,"tokio::time::timeout(","bounded selected write");
  need(graphqlWrite,"if !replayable","legacy requests cannot automatically replay");
  need(graphqlWrite,"error.retryable = false","do not invite a new unknown-outcome command");
  need(s.key,"operation.as_bytes()","scoped key");
  need(s.index,"p.price_list_id IS NULL","Index tracks base, not list policies");
  return errors;
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 const errors=verifyPricingCommandReceipts(readSources());
 if(errors.length){console.error(errors.join("\n"));process.exitCode=1;}
 else console.log("Pricing durable command boundary passed.");
}
