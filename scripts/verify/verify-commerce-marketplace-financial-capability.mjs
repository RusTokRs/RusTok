#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");

function read(relativePath) {
  return fs.readFileSync(path.join(root, relativePath), "utf8");
}

function fail(message) {
  console.error(`commerce marketplace-financial capability guard failed: ${message}`);
  process.exitCode = 1;
}

function requireMatch(source, pattern, message) {
  if (!pattern.test(source)) fail(message);
}

function forbidMatch(source, pattern, message) {
  if (pattern.test(source)) fail(message);
}

function featureBody(source, feature) {
  const escaped = feature.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = source.match(new RegExp(`^${escaped}\\s*=\\s*\\[([^\\]]*)\\]`, "m"));
  if (!match) {
    fail(`missing Cargo feature ${feature}`);
    return "";
  }
  return match[1];
}

const commerceCargo = read("crates/modules/rustok-commerce/Cargo.toml");
const commerceFeature = featureBody(commerceCargo, "marketplace-financial");
for (const dependency of [
  "dep:rustok-marketplace-ports",
  "dep:rustok-marketplace-allocation-ports",
  "dep:rustok-marketplace-commission-ports",
  "dep:rustok-marketplace-balance-ports",
]) {
  if (!commerceFeature.includes(dependency)) {
    fail(`marketplace-financial must enable ${dependency}`);
  }
}
for (const dependency of [
  "rustok-marketplace-ports",
  "rustok-marketplace-allocation-ports",
  "rustok-marketplace-commission-ports",
  "rustok-marketplace-balance-ports",
]) {
  requireMatch(
    commerceCargo,
    new RegExp(`^${dependency}\\s*=\\s*\\{[^}]*optional\\s*=\\s*true[^}]*\\}`, "m"),
    `${dependency} must stay optional in rustok-commerce`,
  );
}
requireMatch(
  commerceCargo,
  /^default\s*=\s*\["server"\]\s*$/m,
  "rustok-commerce defaults must enable the base server only",
);
for (const feature of ["server", "migrations"]) {
  forbidMatch(
    featureBody(commerceCargo, feature),
    /marketplace-financial|dep:rustok-marketplace/,
    `base ${feature} must not select marketplace runtime or DDL`,
  );
}
requireMatch(
  commerceFeature,
  /"marketplace-financial-migrations"/,
  "marketplace-financial runtime must include its DDL profile",
);
requireMatch(
  featureBody(commerceCargo, "marketplace-financial-migrations"),
  /^\s*"migrations"\s*$/,
  "the marketplace DDL profile must not select any runtime",
);

const distributionCargo = read("crates/modules/rustok-distribution/Cargo.toml");
const distributionBase = featureBody(distributionCargo, "mod-commerce");
if (/marketplace/i.test(distributionBase)) {
  fail("rustok-distribution/mod-commerce must not enable marketplace owners");
}
const distributionCapability = featureBody(
  distributionCargo,
  "commerce-marketplace-financial",
);
for (const dependency of [
  "mod-commerce",
  "mod-marketplace_allocation",
  "mod-marketplace_commission",
  "mod-marketplace_balance",
  "rustok-commerce/marketplace-financial",
]) {
  if (!distributionCapability.includes(dependency)) {
    fail(`distribution capability must include ${dependency}`);
  }
}

const serverCargo = read("apps/server/Cargo.toml");
const serverBase = featureBody(serverCargo, "mod-commerce");
if (/marketplace/i.test(serverBase)) {
  fail("server mod-commerce must not enable marketplace owners");
}
const serverCapability = featureBody(serverCargo, "commerce-marketplace-financial");
for (const dependency of [
  "mod-commerce",
  "dep:rustok-marketplace",
  "dep:rustok-marketplace-ports",
  "mod-marketplace_allocation",
  "mod-marketplace_commission",
  "mod-marketplace_balance",
  "rustok-commerce/marketplace-financial",
  "rustok-distribution/commerce-marketplace-financial",
]) {
  if (!serverCapability.includes(dependency)) {
    fail(`server capability must include ${dependency}`);
  }
}

const commerceLib = read("crates/modules/rustok-commerce/src/lib.rs");
forbidMatch(
  commerceLib,
  /fn\s+register_runtime_extensions\s*\(/,
  "base CommerceModule must not hard-require MarketplaceFinancialRuntime during runtime extension registration",
);
requireMatch(
  commerceLib,
  /#\[cfg\(feature = "marketplace-financial"\)\][\s\S]*MarketplaceFinancialRuntime/,
  "marketplace financial listener/runtime use must be feature-gated in CommerceModule",
);

const migrations = read("crates/modules/rustok-commerce/src/migrations/mod.rs");
for (const migration of [
  "m20260721_000001_create_checkout_marketplace_economics_checkpoints",
  "m20260721_000002_create_marketplace_financial_operations",
  "m20260721_000003_create_marketplace_paid_event_inbox",
  "m20260721_000004_create_marketplace_reversal_event_inbox",
  "m20260721_000005_enforce_marketplace_reversal_event_mysql_integrity",
  "m20260721_000006_create_marketplace_reversal_adaptation_failures",
]) {
  requireMatch(
    migrations,
    new RegExp(`#\\[cfg\\(feature = "marketplace-financial-migrations"\\)\\]\\nmod ${migration};`),
    `${migration} must be excluded from base Commerce migrations`,
  );
}

const serviceModules = read("crates/modules/rustok-commerce/src/services/mod.rs");
for (const moduleName of [
  "checkout_marketplace_allocation",
  "checkout_marketplace_commission",
  "checkout_marketplace_economics",
  "marketplace_financial_runtime",
  "marketplace_paid_event_inbox",
  "marketplace_paid_order_financial",
  "marketplace_reversal_event_inbox",
]) {
  requireMatch(
    serviceModules,
    new RegExp(`#\\[cfg\\(feature = "marketplace-financial"\\)\\][\\s\\S]{0,100}(?:mod|pub use) ${moduleName}`),
    `${moduleName} must be feature-gated`,
  );
}

for (const [relativePath, marker] of [
  ["crates/modules/rustok-commerce/src/controllers/mod.rs", "marketplace_financial"],
  ["crates/modules/rustok-commerce/src/graphql/mod.rs", "marketplace_financial"],
  ["crates/modules/rustok-commerce/src/graphql_runtime.rs", "marketplace_financial_runtime"],
  ["crates/modules/rustok-commerce/src/openapi.rs", "openapi_marketplace_financial.rs"],
]) {
  const source = read(relativePath);
  requireMatch(
    source,
    /#\[cfg\(feature = "marketplace-financial"\)\]/,
    `${relativePath} must contain marketplace-financial gating for ${marker}`,
  );
}

const pipeline = read(
  "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline_owner_ports.rs",
);
requireMatch(
  pipeline,
  /#\[cfg\(not\(feature = "marketplace-financial"\)\)\][\s\S]*marketplace checkout lines require the `marketplace-financial` Commerce capability/,
  "base staged checkout must fail closed for marketplace lines before capture",
);

const runtime = read("crates/modules/rustok-commerce/src/services/marketplace_financial_runtime.rs");
requireMatch(
  runtime,
  /from_selected_ports[\s\S]*financial_provider: MarketplaceFinancialProviderRuntime/,
  "mounted financial runtime must consume the selected owner ports",
);

const providerRuntime = read("apps/server/src/services/commerce_provider_runtime.rs");
requireMatch(providerRuntime, /compose_marketplace_financial_runtime[\s\S]*in_process_marketplace_commission_runtime[\s\S]*allocation\.read_port\(\)[\s\S]*in_process_marketplace_ledger_runtime[\s\S]*from_selected_ledger_runtime\(\s*allocation\.command_port\(\)/,
  "server composition must use one selected Allocation read and command chain");
forbidMatch(runtime.split("#[cfg(test)]")[0], /MarketplaceAllocationService::new|in_process_marketplace_allocation_runtime|rustok_marketplace::|MarketplaceFinancialOrchestrationService::new/,
  "production Commerce runtime must neither construct Allocation nor the root owner");
forbidMatch(commerceCargo.split("[dev-dependencies]")[0], /^rustok-marketplace\s*=|dep:rustok-marketplace"/m,
  "Commerce must consume the portable family contract, not the root runtime");
requireMatch(providerRuntime, /selected_financial\.unwrap_or_else[\s\S]*in_process_marketplace_financial_provider_runtime\([\s\S]*commission\.command_port\(\),[\s\S]*ledger\.command_port\(\)/,
  "native root composition must use selected Commission and Balance; an explicit provider wins");
const paidInbox = read("crates/modules/rustok-commerce/src/services/marketplace_paid_event_inbox.rs");
const paidHandler = read("crates/modules/rustok-commerce/src/services/marketplace_paid_order_financial.rs");
const operator = read("crates/modules/rustok-commerce/src/services/marketplace_financial_operator.rs");
const worker = read("apps/server/src/services/marketplace_financial_worker.rs");
const paidDispatcher = read("apps/server/src/services/module_event_dispatcher.rs");
const module = read("crates/modules/rustok-commerce/src/module.rs");
for (const [source, label] of [[paidInbox, "paid inbox"], [paidHandler, "paid handler"], [operator, "operator"], [runtime, "runtime"], [worker, "worker"]]) {
  forbidMatch(source, /OrderService::new|OrderServiceRuntime|with_order_native_runtime/, `${label} cannot reconstruct a native Order owner`);
}
requireMatch(paidInbox, /read_checkout_order\(context, request\.clone\(\)\)[\s\S]*validate_checkout_order_projection_response\(tenant_id, &request, &order\)/,
  "paid inbox must validate the exact selected checkout projection");
requireMatch(paidInbox, /expected_cart_id: operation\.cart_id/, "paid event must request its persisted checkout Cart identity");
requireMatch(paidInbox, /find_bound\([\s\S]*operation\.snapshot_hash\.as_deref\(\)/, "paid event must read the frozen bounded order plan");
requireMatch(paidDispatcher, /select_marketplace_checkout_order_projection\([\s\S]*enriched\.insert\(projection\.clone\(\)\)[\s\S]*with_order_projection\(projection\)/,
  "activated projection must be shared by listener and worker");
requireMatch(providerRuntime, /financial\.with_order_projection\(selected\.clone\(\)\)/,
  "HTTP/GraphQL financial runtime must use the selected checkout read");
requireMatch(module, /financial_runtime\.paid_event_inbox\(ctx\.db\.clone\(\), event_bus\)/,
  "listener must use the runtime's inbox");
requireMatch(worker, /financial_runtime\.paid_event_inbox\(db\.clone\(\), event_bus\)/,
  "recovery must use the same runtime inbox");
const paymentRead = read("crates/modules/rustok-commerce/src/services/marketplace_payment_read.rs");
const providerPaid = read("crates/modules/rustok-commerce/src/services/marketplace_provider_paid_event_adapter.rs");
const providerReversal = read("crates/modules/rustok-commerce/src/services/marketplace_provider_reversal_event_adapter.rs");
const reversalBackfill = read("crates/modules/rustok-commerce/src/services/marketplace_provider_reversal_backfill.rs");
const reversalOperator = read("crates/modules/rustok-commerce/src/services/marketplace_reversal_operator.rs");
const paymentEventProjection = read("crates/modules/rustok-payment/ports/src/provider_event.rs");
for (const [source, label] of [
  [paidInbox, "paid inbox"], [paidHandler, "paid handler"], [providerPaid, "provider paid adapter"],
  [providerReversal, "provider reversal adapter"], [reversalOperator, "reversal operator"], [reversalBackfill, "backfill"],
]) {
  forbidMatch(source, /PaymentService::new|payment_service:\s*PaymentService/, `${label} cannot reconstruct native Payment reads`);
}
requireMatch(paymentRead, /owner\s*\.ok_or_else\(owner_unavailable\)\?[\s\S]*read_payment_collection_projection\([\s\S]*validate_payment_collection_projection_response\(tenant_id, &request, &response\)/,
  "marketplace collection projection must prove selected exact scope");
requireMatch(paymentRead, /read_refund_projection\([\s\S]*validate_refund_projection_response\(tenant_id, &request, &response\)/,
  "marketplace refund projection must prove selected exact scope");
requireMatch(paidInbox, /validate_checkout_payment_response\([\s\S]*&identity,[\s\S]*Some\(event\.payment_collection_id\),[\s\S]*payment/,
  "paid inbox must prove exact saved Payment identity against checkout/order/plan");
requireMatch(providerReversal, /collection\.refunds\.iter\(\)\.any\([\s\S]*refund\.id == source_id[\s\S]*RefundStatusKind::Refunded/,
  "refund reversal must prove the same completed refund in selected collection");
requireMatch(paidDispatcher, /select_marketplace_payment_admin_read\([\s\S]*ctx\.shared_insert\(payment_read\.clone\(\)\)[\s\S]*with_payment_read\(payment_read\)/,
  "event listeners and workers must share the same selected Payment authority");
requireMatch(providerRuntime, /select_payment_admin_read\(server, enabled, local\)[\s\S]*with_payment_read\(/,
  "HTTP/GraphQL financial runtime must reuse the resolved Payment admin read");
requireMatch(runtime, /payment_read:\s*Option<Arc<dyn PaymentAdminReadPort>>/,
  "financial runtime must carry the optional defining Payment contract");
requireMatch(paymentEventProjection, /pub struct PaymentProviderEventSnapshot/,
  "normalized provider snapshot is owned by Payment ports");
forbidMatch(paymentEventProjection, /sea_orm|raw_payload|PaymentService/,
  "portable provider snapshot must not contain storage or raw provider payload");
requireMatch(paymentEventProjection, /pub trait PaymentProviderProcessedEventObserver/,
  "selected event observer is owned by Payment ports");
requireMatch(paymentEventProjection, /validate_payment_provider_observation\(&context, &event\)\?;[\s\S]*observer\.observe/,
  "observer selection proves exact normalized callback before dispatch");
forbidMatch(runtime, /use rustok_payment::PaymentProviderEventObservers/,
  "Commerce must not import the native observer carrier");
requireMatch(providerReversal, /validate_payment_provider_observation\(&context, &event\)/,
  "direct reversal callback must prove identity before owner reads");
const paymentObserverOwner = read("crates/modules/rustok-payment/src/services/provider_event_observer.rs");
const paymentIngressOwner = read("crates/modules/rustok-payment/src/services/provider_event_ingress.rs");
const paymentRecoveryOwner = read("crates/modules/rustok-payment/src/services/provider_event_recovery.rs");
requireMatch(paymentObserverOwner, /self\.domain\.apply\(context\.clone\(\), event\.clone\(\)\)\.await\?;[\s\S]*self\.observers\.observe/,
  "owner must apply the domain before invoking selected observer");
for (const source of [paymentIngressOwner, paymentRecoveryOwner]) {
  requireMatch(source, /self\.applier\.apply\(context, normalized\.clone\(\)\)\.await[\s\S]*mark_processed/,
    "journal processed checkpoint must follow owner applier and selected observer");
}
requireMatch(paymentEventProjection, /pub trait PaymentProviderEventReadPort/,
  "processed journal recovery reads belong to Payment ports");
requireMatch(providerReversal, /list_processed_reversal_page\(request\.clone\(\)\)[\s\S]*validate_processed_payment_reversal_page/,
  "worker validates selected source page before filtering");
const reversalOperatorRead = read("crates/modules/rustok-commerce/src/services/marketplace_reversal_operator.rs");
requireMatch(reversalOperatorRead, /find_processed_reversal_event[\s\S]*validate_processed_payment_reversal_lookup[\s\S]*reset_for_retry/,
  "operator must prove exact processed event before resetting durable failure");
for (const source of [providerReversal, reversalOperatorRead, runtime]) {
  forbidMatch(source, /PaymentProviderEventJournal|rustok_payment::PaymentError/,
    "Marketplace recovery must not depend on native Payment storage");
}
requireMatch(paidDispatcher, /select_marketplace_payment_event_read[\s\S]*ctx\.shared_insert\(payment_event_read\.clone\(\)\)[\s\S]*with_payment_event_read\(payment_event_read\)/,
  "worker runtime shares the selected processed-event reader");
requireMatch(providerRuntime, /select_payment_event_read\(server, enabled, local\)[\s\S]*with_payment_event_read\(/,
  "serving runtime reuses the selected processed-event reader");
const familyManifest = read("crates/modules/rustok-marketplace/ports/Cargo.toml");
forbidMatch(familyManifest, /sea-orm|rustok-core|rustok-marketplace-balance\s*=|rustok-marketplace-commission\s*=/,
  "Marketplace root contract must be portable without owner runtimes");
const reversalInbox = read("crates/modules/rustok-commerce/src/services/marketplace_reversal_event_inbox.rs");
requireMatch(reversalInbox, /validate_financial_reversal_response\(event\.tenant_id, &request, &response\)/,
  "Commerce must validate exact selected root reversal evidence before acknowledging the event");
requireMatch(
  providerRuntime,
  /#\[cfg\(feature = "commerce-marketplace-financial"\)\][\s\S]*MarketplaceFinancialRuntime/,
  "server MarketplaceFinancialRuntime composition must be capability-gated",
);

const hardened = read("crates/modules/rustok-commerce/src/services/checkout_marketplace_financial_hardened.rs");
requireMatch(hardened, /expected_assessment_set_hash: Some\(checkpoint\.assessment_set_hash\.clone\(\)\)[\s\S]*expected_currency_code: Some\(checkpoint\.currency_code\.clone\(\)\)/,
  "checkout must bind ledger admission to the exact pre-capture assessment set and currency");
requireMatch(hardened, /validate_ledger\(&ledger, tenant_id, captured, &checkpoint\)[\s\S]*complete_with_ledger\(/,
  "checkout must validate the selected ledger before completing its financial journal");
requireMatch(hardened, /verify_ledger_assessment_postings\([\s\S]*&checkpoint\.assessment_set_hash/,
  "checkout must validate exact ledger posting evidence rather than aggregate totals alone");
const balancePortsManifest = read("crates/modules/rustok-marketplace-balance/ports/Cargo.toml");
forbidMatch(balancePortsManifest, /sea-orm|rustok-core|rustok-accounting|rustok-marketplace-balance\s*=/,
  "published Balance contracts must not depend on storage or an owner runtime");
for (const manifest of [commerceCargo, read("crates/modules/rustok-marketplace/Cargo.toml"), read("crates/modules/rustok-marketplace-payout/Cargo.toml")]) {
  forbidMatch(manifest.split("[dev-dependencies]")[0], /^rustok-marketplace-balance\s*=|^rustok-marketplace-balance\.workspace|dep:rustok-marketplace-balance"/m,
    "production Balance consumers must use the published package");
}

const accountingPorts = read("crates/modules/rustok-accounting/ports/Cargo.toml");
forbidMatch(accountingPorts, /sea-orm|rustok-core|rustok-accounting\s*=/,
  "Accounting journal contracts must not import owner or storage");
const accountingJournalPort = read("crates/modules/rustok-accounting/ports/src/journal.rs");
requireMatch(accountingJournalPort, /pub trait AccountingJournalPort[\s\S]*post_transaction[\s\S]*post_storno_reversal[\s\S]*pub trait AccountingJournalReadPort/,
  "Accounting must publish the real raw journal and immutable original read, not substitute document posting");
const balanceManifest = read("crates/modules/rustok-marketplace-balance/Cargo.toml").split("[dev-dependencies]")[0];
forbidMatch(balanceManifest, /^rustok-accounting\s*=|dep:rustok-accounting"/m,
  "Balance must not import Accounting runtime");
requireMatch(balanceManifest, /rustok-accounting-ports\s*=/, "Balance must consume the published Accounting contract");
const accountingBridge = read("crates/modules/rustok-marketplace-balance/src/accounting_bridge.rs");
requireMatch(accountingBridge, /verify_raw_journal_response\(tenant, &input, &response\)/,
  "Bridge must validate exact response accounting lines");
requireMatch(accountingBridge, /read_transaction\([\s\S]*verify_full_storno_request\([\s\S]*\.post_storno_reversal\([\s\S]*verify_full_storno_response\(/,
  "Bridge must verify the immutable original and exact inverse before full storno");
const payoutManifest = read("crates/modules/rustok-marketplace-payout/ports/Cargo.toml");
forbidMatch(payoutManifest, /sea-orm|rustok-core|rustok-marketplace-balance|rustok-marketplace-payout\s*=/,
  "published Payout contracts must be storage and foreign-runtime free");
const rootMarketplace = read("crates/modules/rustok-marketplace/Cargo.toml").split("[dev-dependencies]")[0];
forbidMatch(rootMarketplace, /^rustok-marketplace-payout\s*=|^rustok-marketplace-payout\.workspace/m,
  "Marketplace root must not import the Payout runtime");
requireMatch(rootMarketplace, /rustok-marketplace-payout-ports\.workspace/,
  "Marketplace root must consume the published Payout package");
const payoutService = read("crates/modules/rustok-marketplace-payout/src/service.rs");
requireMatch(payoutService, /replay_existing\([\s\S]*load_selected_entries\([\s\S]*admit_receipt\(/,
  "completed payout receipts must replay before reading Ledger and new receipt admission");
requireMatch(payoutService, /read_seller_entries_by_ids\([\s\S]*ledger_entry_ids: input\.ledger_entry_ids\.clone\(\)/,
  "Payout must ask for only the exact requested ledger entry IDs");
forbidMatch(payoutService, /\.list_seller_entries\(/, "Payout must never scan a seller's ledger history");
requireMatch(payoutService, /!wanted\.contains\(&entry\.id\) \|\| found\.contains_key\(&entry\.id\)/,
  "Payout must reject extras or duplicate IDs from the selected reader");
requireMatch(providerRuntime, /in_process_marketplace_payout_runtime\(\s*server\.db_clone\(\),\s*ledger\.read_port\(\)/,
  "Native Payout must bind to the selected Ledger reader");
const payoutDirectory = read("crates/modules/rustok-marketplace/src/payout_directory.rs");
requireMatch(payoutDirectory, /validate_payout_response\(tenant,/, "Marketplace must validate selected Payout observations");
const dispatcher = read("apps/server/src/services/module_event_dispatcher.rs");
requireMatch(
  dispatcher,
  /#\[cfg\(feature = "commerce-marketplace-financial"\)\]\s*\n\s*spawn_marketplace_financial_worker_if_enabled/,
  "marketplace financial worker startup must be capability-gated",
);

const serverServices = read("apps/server/src/services/mod.rs");
requireMatch(
  serverServices,
  /#\[cfg\(feature = "commerce-marketplace-financial"\)\]\s*\n\s*pub mod marketplace_financial_worker;/,
  "marketplace financial worker module must be capability-gated",
);

if (!process.exitCode) {
  console.log("commerce marketplace-financial capability guard: source contract OK");
}
