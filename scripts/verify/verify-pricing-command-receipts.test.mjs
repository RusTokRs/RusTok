import assert from "node:assert/strict";
import test from "node:test";
import {readSources,verifyPricingCommandReceipts} from "./verify-pricing-command-receipts.mjs";
const baseline=readSources();
test("actual Pricing receipt boundary passes",()=>assert.deepEqual(verifyPricingCommandReceipts(baseline),[]));
for(const [key,marker,replacement] of [
 ["write","idempotency::observe_receipt","unsafe_observe"],
 ["write","idempotency::admit(","unsafe_admit("],
 ["write","idempotency::complete(&txn, lease, &value)","store_after_commit()"],
 ["write","txn.rollback().await","drop(txn)"],
 ["write","idempotency::release_retryable(&self.db, lease, &public)","unsafe_release()"],
 ["dto","expected_price: Option<ExpectedPriceState>","unsafe_expected: bool"],
 ["owner","verify_expected_price(existing.as_ref(), expected)","skip_expectation()"],
 ["owner","read_variant_parents_in_tx","lock_variant_for_pricing_in_tx"],
 ["owner","verify_expected_list","skip_list_expectation"],
 ["owner","PriceListPolicyEvent::ScopeChanged","DomainEvent::PriceUpdated"],
 ["owner","PriceListPolicyEvent::RuleChanged","DomainEvent::PriceUpdated"],
 ["graphql","scoped_caller_idempotency_key","subject_key"],
 ["graphql",".with_idempotency_key(key)",".with_idempotency_key(correlation_id)"],
 ["graphql","tokio::time::timeout(","unbounded_write("],
 ["graphql","error.retryable = false","error.retryable = true"],
 ["registry",".chain(PRICE_LIST_POLICY_EVENT_SCHEMAS.iter())",""],
 ["index","p.price_list_id IS NULL","p.price_list_id IS NOT NULL"],
]){
 test("rejects "+key+": "+marker,()=>{
   assert.ok(baseline[key].includes(marker));
   assert.notDeepEqual(verifyPricingCommandReceipts({...baseline,[key]:baseline[key].replaceAll(marker,replacement)}),[]);
 });
}
