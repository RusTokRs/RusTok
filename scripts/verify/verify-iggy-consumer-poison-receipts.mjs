#!/usr/bin/env node

import { readFileSync } from "node:fs";

const files = {
  cargo: readFileSync("crates/modules/rustok-iggy-connector/Cargo.toml", "utf8"),
  migrations: readFileSync(
    "crates/modules/rustok-iggy-connector/src/migrations.rs",
    "utf8",
  ),
  receipts: readFileSync(
    "crates/modules/rustok-iggy-connector/src/consumer_poison_receipt.rs",
    "utf8",
  ),
  decodeFailure: readFileSync(
    "crates/modules/rustok-iggy/src/contract_decode_failure.rs",
    "utf8",
  ),
  contractCursor: readFileSync(
    "crates/modules/rustok-iggy/src/contract_consumer.rs",
    "utf8",
  ),
  consumer: readFileSync(
    "crates/modules/rustok-social-graph/src/index_consumer.rs",
    "utf8",
  ),
  events: readFileSync("crates/modules/rustok-events-module/embedded/src/contract_consumer.rs", "utf8"),
  worker: readFileSync(
    "apps/server/src/services/social_graph_index_worker.rs",
    "utf8",
  ),
  forumWorker: readFileSync(
    "apps/server/src/services/forum_search_contract_consumer.rs",
    "utf8",
  ),
};

const failures = [];

function requireText(name, source, text) {
  if (!source.includes(text)) {
    failures.push(`${name} is missing required marker: ${text}`);
  }
}

function forbidText(name, source, text) {
  if (source.includes(text)) {
    failures.push(`${name} contains forbidden marker: ${text}`);
  }
}

for (const marker of [
  'sea-orm = { workspace = true, optional = true }',
  'migrations = ["dep:sea-orm", "dep:sea-orm-migration"]',
]) {
  requireText("Iggy connector durable-storage feature", files.cargo, marker);
}

for (const marker of [
  "m20260728_000001_create_consumer_poison_receipts::Migration",
  "CREATE TABLE IF NOT EXISTS iggy_consumer_poison_receipts",
  "CONSTRAINT uq_iggy_consumer_poison_source UNIQUE",
  "payload BYTEA NOT NULL",
  "payload BLOB NOT NULL",
  "state IN ('reserved', 'publishing', 'published', 'acknowledged')",
  "idx_iggy_consumer_poison_state",
]) {
  requireText("Iggy consumer poison migration", files.migrations, marker);
}
for (const forbidden of [
  "octet_length(payload) > 0",
  "CHECK (length(payload) > 0)",
]) {
  forbidText("exact payload migration", files.migrations, forbidden);
}

for (const marker of [
  "pub struct ConsumerPoisonIdentity",
  "delivery_id: Uuid",
  "consumer_group: String",
  "source_stream: String",
  "source_topic: String",
  "source_partition: u32",
  "source_offset: u64",
  "payload: Vec<u8>",
  "pub const fn delivery_id(&self) -> Uuid",
  "pub const fn source_offset(&self) -> u64",
  "pub fn payload(&self) -> &[u8]",
  "pub struct ConsumerPoisonReceiptStore",
  "pub async fn find(",
  "pub async fn reserve_and_claim",
  "pub async fn release_claim",
  "pub async fn mark_published",
  "pub async fn mark_acknowledged",
  "ConsumerPoisonPublishClaim::AlreadyPublished",
  "ConsumerPoisonPublishClaim::AlreadyAcknowledged",
  '"iggy.connector.poison_identity_conflict"',
  "first_delivery_attempt_count",
  "source_offset_i64",
  "stored_payload != identity.payload",
  "select_receipt_by_delivery_id_sql",
  "lease_expires_at <= CURRENT_TIMESTAMP",
  "ConsumerPoisonPublishClaim::ReconciliationRequired",
  "expired_publishing_lease_cannot_authorize_second_broker_send",
  "retained.stable_error_code",
  "retained.first_delivery_attempt_count",
  "identity_is_immutable_and_empty_payload_is_valid",
  "same_delivery_id_rejects_different_source_coordinates",
]) {
  requireText("Iggy consumer poison receipt store", files.receipts, marker);
}

const productionReceipts = files.receipts.split("#[cfg(test)]")[0];
requireText(
  "Iggy poison claim must allow only fresh reservations",
  productionReceipts,
  "AND state = 'reserved'",
);
forbidText(
  "Iggy poison claim must never take over expired publishing attempts",
  productionReceipts,
  "OR (state = 'publishing' AND lease_expires_at <= CURRENT_TIMESTAMP)",
);
for (const forbidden of [
  "pub delivery_id:",
  "pub consumer_group:",
  "pub source_stream:",
  "pub source_topic:",
  "pub source_partition:",
  "pub source_offset:",
  "pub payload:",
  "payload.is_empty()",
  "tenant_id",
  "event_id",
  "DomainEvent",
  "ContractEventEnvelope",
  "acknowledge(",
  "move_to_dlq(",
  "Uuid::new_v4()",
  "receipt.stable_error_code != stable_error_code",
  "receipt.delivery_attempt_count !=",
  "observed_delivery_attempt_count == receipt",
]) {
  forbidText("neutral poison receipt production code", productionReceipts, forbidden);
}

for (const marker of [
  "pub fn delivery_id(&self) -> Uuid",
  "pub fn raw_payload(&self) -> &[u8]",
  "pub const fn offset(&self) -> u64",
  "pub const fn stable_error_code(&self) -> &'static str",
  "pub fn to_dlq_entry(&self, retry_count: u32)",
]) {
  requireText("raw decode-failure bridge facts", files.decodeFailure, marker);
}

for (const marker of [
  "pub enum PersistentContractDelivery",
  "PersistentContractDelivery::DecodeFailure",
  "pub async fn receive_delivery",
  "pub async fn acknowledge_decode_failure",
]) {
  requireText("typed contract cursor", files.contractCursor, marker);
}

for (const marker of [
  "pub async fn project_consumed(",
  "pub async fn prepare_decode_failure_acknowledgement(",
  "pub async fn acknowledge_consumed",
]) {
  requireText("Social Graph owner delivery adapter", files.consumer, marker);
}
for (const marker of [
  "pub async fn receive_delivery(",
  "PersistentContractDelivery::DecodeFailure",
  "pub async fn acknowledge_decode_failure(",
  "self.group.acknowledge_decode_failure(&failure.0).await",
]) {
  requireText("Events-owned contract cursor", files.events, marker);
}
for (const marker of [
  "ContractDelivery::DecodeFailure(failure)",
  "rustok_events_module::receive_delivery_until_stop(",
  "ConsumerPoisonReceiptStore::new(ctx.db_clone())",
  "group.neutral_poison_identity(&poison)",
  "establish_neutral_poison_result(",
  "acknowledge_raw_poison_result(",
  "group.acknowledge_neutral_decode_failure(",
  "undecodable broker offset uncommitted",
]) {
  requireText("Social Graph raw poison worker", files.worker, marker);
}
for (const marker of [
  "rustok_events_module::receive_delivery_until_stop(",
  "establish_neutral_poison_result(",
  "lookup_neutral_poison_receipt(",
]) {
  requireText("Forum Search neutral poison worker", files.forumWorker, marker);
}
for (const worker of [files.worker, files.forumWorker]) {
  for (const forbidden of [".reserve_and_claim(", ".release_claim(", ".mark_published(identity,", ".mark_acknowledged(identity)", "ConsumerPoisonIdentity::new("]) {
    forbidText("host must delegate neutral poison persistence protocol", worker, forbidden);
  }
}
for (const marker of [
  "m20261211_000001_scope_consumer_poison_receipts",
  "PRIMARY KEY (consumer_group, delivery_id)",
  "publication_id",
]) {
  requireText("group-scoped poison migration", files.migrations, marker);
}
requireText("group-scoped UUID lookup", files.receipts,
  "WHERE delivery_id = {prefix}1 AND consumer_group = {prefix}2");
requireText("exact receipt mutation fence", files.receipts,
  "AND delivery_id = {prefix}7 AND payload = {prefix}8");

const deliveryLookup = files.receipts.indexOf(
  "select_receipt_by_delivery_id_sql(backend, true)",
);
const insert = files.receipts.indexOf("insert_receipt_sql(backend)", deliveryLookup);
const sourceSelect = files.receipts.indexOf(
  "select_receipt_by_source_sql(backend, true)",
  insert,
);
const claim = files.receipts.indexOf("claim_receipt_sql(backend)", sourceSelect);
if (
  deliveryLookup < 0 ||
  insert <= deliveryLookup ||
  sourceSelect <= insert ||
  claim <= sourceSelect
) {
  failures.push(
    "receipt reservation must validate delivery UUID, persist, reload exact source identity, and only then claim publication",
  );
}

// Reading a SQL-only derived expiry flag after decoding into the deliberately
// lease-free public receipt type is a Rust type error. Preserve this ordering
// for the concurrent failed-claim fallback.
const fallbackStart = files.receipts.indexOf(
  "let current = transaction",
  files.receipts.indexOf("claim_receipt_sql(backend)", sourceSelect),
);
const fallbackEnd = files.receipts.indexOf(
  "pub async fn release_claim(",
  fallbackStart,
);
const fallback = fallbackStart >= 0 && fallbackEnd > fallbackStart
  ? files.receipts.slice(fallbackStart, fallbackEnd)
  : "";
const sqlExpiryRead = fallback.indexOf(
  "let publishing_expired = publishing_claim_expired(&current)?;",
);
const receiptDecode = fallback.indexOf(
  "let current = decode_and_validate_receipt(&current, identity, backend)?;",
);
if (sqlExpiryRead < 0 || receiptDecode <= sqlExpiryRead) {
  failures.push(
    "poison claim fallback must read SQL-only expiry before decoding QueryResult into neutral receipt",
  );
}

const decodedStart = files.worker.indexOf("async fn process_delivery(");
const decodedLookup = files.worker.indexOf("lookup_neutral_poison_receipt(", decodedStart);
const decodedRecovery = files.worker.indexOf("acknowledge_neutral_event_with_preparation(", decodedLookup);
const decodedProject = files.worker.indexOf("consumer.project_consumed(consumed)", decodedStart);
if (decodedStart < 0 || decodedLookup <= decodedStart || decodedRecovery <= decodedLookup || decodedProject <= decodedRecovery) {
  failures.push("Social Graph must recover neutral poison before any typed projection");
}
const decodedRecoveryFlow = files.worker.slice(decodedLookup, decodedProject);
for (const marker of [
  "ensure_no_owner_dlq_for_neutral_event(consumed)",
  "ConsumerPoisonReceiptState::Reserved | ConsumerPoisonReceiptState::Publishing",
  "establish_neutral_poison_result(",
  "&receipt.stable_error_code, receipt.first_delivery_attempt_count",
  "prepare_neutral_event_acknowledgement(consumed)",
]) {
  requireText("Social Graph decoded neutral recovery", decodedRecoveryFlow, marker);
}
for (const forbidden of ["publish_consumed_to_dlq(", "project_consumed(", "acknowledge_terminal_result("]) {
  forbidText("decoded neutral recovery must not execute a new owner effect", decodedRecoveryFlow, forbidden);
}
const typedAckStart = files.events.indexOf("pub async fn acknowledge_neutral_event_with_preparation<");
const typedAckEnd = files.events.indexOf("pub async fn acknowledge_neutral_decode_failure", typedAckStart);
const typedAck = files.events.slice(typedAckStart, typedAckEnd);
const typedPrep = typedAck.indexOf("preparation.await?");
const typedPhysicalAck = typedAck.indexOf("self.acknowledge(delivery)");
if (typedPrep < 0 || typedPhysicalAck <= typedPrep) {
  failures.push("Events must prepare the decoded neutral owner before broker ACK");
}
requireText("Social Graph decoded neutral owner retention", files.consumer,
  "self.projector.acknowledge_outbox_event(consumed.envelope()).await?");

const rawStart = files.worker.indexOf("async fn process_decode_failure(");
const ackStart = files.worker.indexOf("async fn acknowledge_raw_poison_result(", rawStart);
const rawFlow = rawStart >= 0 && ackStart > rawStart
  ? files.worker.slice(rawStart, ackStart) : "";
const projectionRecovery = rawFlow.indexOf("prepare_raw_projection_acknowledgement(failure)");
const projectionAck = rawFlow.indexOf("group.acknowledge_decode_failure(failure)", projectionRecovery);
const ownerRecovery = rawFlow.indexOf("find_raw_owner_dlq_recovery(failure)");
if (projectionRecovery < 0 || projectionAck <= projectionRecovery || ownerRecovery <= projectionAck) {
  failures.push("Social Graph must recover positive physical completion before poison selection");
}
const ownerAck = rawFlow.indexOf("acknowledge_raw_owner_dlq(failure, recovery", ownerRecovery);
const shared = rawFlow.indexOf("establish_neutral_poison_result(");
if (ownerRecovery < 0 || ownerAck <= ownerRecovery || shared <= ownerAck) {
  failures.push("Social Graph must recover existing owner DLQ before choosing neutral poison");
}
requireText("owner and neutral conflict fence", rawFlow,
  "conflicting owner and neutral poison receipts; reconciliation required");
for (const marker of [
  "find_by_physical_source(",
  "DlqRecoveryRequiresCompatibleDecoder",
  "receipt.publishing_expired",
  "pub async fn acknowledge_raw_owner_dlq",
]) {
  requireText("Social Graph raw owner recovery", files.consumer, marker);
}
const ownerStore = readFileSync("crates/modules/rustok-social-graph/src/index_dlq_receipt.rs", "utf8");
const projectionStart = files.consumer.indexOf("pub async fn project_consumed(");
const projectionEnd = files.consumer.indexOf("pub async fn acknowledge_consumed", projectionStart);
const projectionFlow = files.consumer.slice(projectionStart, projectionEnd);
const projectionFence = projectionFlow.indexOf("SocialGraphIndexDlqReceiptStore::admit_projection(&transaction, &identity)");
const indexApply = projectionFlow.indexOf(".apply_in_transaction(&transaction");
const completionWrite = projectionFlow.indexOf("record_projection_completion(&transaction, &identity)");
const projectionCommit = projectionFlow.indexOf("transaction.commit()", completionWrite);
if (projectionFence < 0 || indexApply <= projectionFence || completionWrite <= indexApply || projectionCommit <= completionWrite) {
  failures.push("Social Graph must fence physical projection and commit completion with the Index mutation");
}
requireText("positive completion fences both poison choices", ownerStore,
  "social_graph_index_source_completions");
requireText("neutral positive-result guard", ownerStore,
  "if projection_completion_row(");
requireText("Social Graph installs transactional owner guard", files.worker,
  "consumer.guard_neutral_poison_receipts(");
requireText("owner reservation checks neutral choice under common fence", ownerStore,
  "fence_owner_poison_claim(");
requireText("neutral guard reads owner store on reservation transaction", ownerStore,
  "impl ConsumerPoisonClaimGuard for SocialGraphIndexDlqReceiptStore");
requireText("neutral claim checks competing owner after common fence", files.receipts,
  "guard.check(transaction, identity).await?");
requireText("poison choice uses a transaction-scoped fence", files.receipts,
  "pg_advisory_xact_lock(hashtextextended");
const fenceCall = files.receipts.indexOf("lock_poison_choice(", files.receipts.indexOf("async fn reserve_and_claim_in_transaction("));
const guardCall = files.receipts.indexOf("guard.check(transaction, identity).await?", fenceCall);
const receiptLock = files.receipts.indexOf("select_receipt_by_delivery_id_sql(backend, true)", guardCall);
if (fenceCall < 0 || guardCall <= fenceCall || receiptLock <= guardCall) {
  failures.push("neutral reservation must fence, check competing owner and only then lock receipt rows");
}
for (const marker of [
  "pub(crate) async fn find_by_physical_source(",
  "if rows.len() > 1",
  "stored_payload.as_slice() != payload",
  "physical_recovery_requires_exact_bytes_and_a_single_owner",
]) {
  requireText("exact physical owner receipt lookup", ownerStore, marker);
}
const hostAck = rawFlow.indexOf("acknowledge_raw_poison_result(", shared);
if (shared < 0 || hostAck <= shared) {
  failures.push("Social Graph must establish a durable neutral result before owner ACK");
}
const protocolStart = files.events.indexOf("pub async fn establish_neutral_poison_result(");
const markStart = files.events.indexOf("async fn settle_neutral_poison_publication(", protocolStart);
const protocol = protocolStart >= 0 && markStart > protocolStart
  ? files.events.slice(protocolStart, markStart) : "";
const lookup = protocol.indexOf("lookup_neutral_poison_receipt(store, identity");
const gate = protocol.indexOf("!policy.dlq_enabled && existing.is_none()");
const reserve = protocol.indexOf(".reserve_and_claim(");
const send = protocol.indexOf("group.publish_poison(&poison).await");
const settle = protocol.indexOf("settle_neutral_poison_publication(", send);
if (lookup < 0 || gate <= lookup || reserve <= gate || send <= reserve || settle <= send) {
  failures.push("Events must look up, gate, reserve, publish once and durably settle before returning");
}
for (const marker of [
  "neutral_identity_matches(&group.consumer_group, identity, poison)",
  "ConsumerPoisonPublishClaim::ReconciliationRequired",
  "return Err(NeutralPoisonError::PublicationAmbiguous)",
  "return Ok(true)",
]) {
  requireText("Events neutral poison safety", protocol, marker);
}
requireText("Events group identity fence", files.events, "identity.consumer_group() == consumer_group");
requireText("Events exact-byte identity fence", files.events, "identity.payload() == poison.raw_payload()");
for (const forbidden of [".release_claim(", ".acknowledge(", ".acknowledge_decode_failure("]) {
  forbidText("Events neutral publication must neither replay nor ACK", protocol, forbidden);
}
const markEnd = files.events.indexOf("#[cfg(test)]", markStart);
const markBody = markStart >= 0 && markEnd > markStart
  ? files.events.slice(markStart, markEnd) : "";
requireText("Events durable publication settlement", markBody, ".mark_published(identity, publisher)");
for (const forbidden of ["publish_poison(", "move_to_dlq(", "acknowledge_decode_failure", "mark_acknowledged"]) {
  forbidText("Events published-only retry", markBody, forbidden);
}

const decodedAckStart = files.worker.indexOf("async fn acknowledge_terminal_result(");
const rawAckBody =
  ackStart >= 0 && decodedAckStart > ackStart
    ? files.worker.slice(ackStart, decodedAckStart)
    : "";
requireText("Social Graph owner preparation callback", rawAckBody, ".prepare_decode_failure_acknowledgement(failure)");
requireText("Social Graph owner error classification", rawAckBody, "error.is_retryable()");
requireText("Social Graph delegates ACK recovery", rawAckBody, ".acknowledge_neutral_decode_failure(");
const ackProtocolStart = files.events.indexOf("async fn acknowledge_neutral_result<");
const retryStart = files.events.indexOf("async fn retry_neutral_acknowledgement", ackProtocolStart);
const ackProtocol = ackProtocolStart >= 0 && retryStart > ackProtocolStart
  ? files.events.slice(ackProtocolStart, retryStart) : "";
const ackLookup = ackProtocol.indexOf("lookup_neutral_poison_receipt(");
const publishedGate = ackProtocol.indexOf("ConsumerPoisonReceiptState::Published | ConsumerPoisonReceiptState::Acknowledged");
const sourceAck = ackProtocol.indexOf("retry_neutral_acknowledgement(");
const receiptAck = ackProtocol.indexOf("store.mark_acknowledged(identity).await");
if (ackLookup < 0 || publishedGate <= ackLookup || sourceAck <= publishedGate || receiptAck <= sourceAck) {
  failures.push("Events must verify durable terminal receipt before source ACK, then mark acknowledged best-effort");
}
const decodeAckStart = files.events.indexOf("pub async fn acknowledge_neutral_decode_failure");
const decodeAckEnd = files.events.indexOf("pub async fn publish_poison", decodeAckStart);
const decodeAck = decodeAckStart >= 0 && decodeAckEnd > decodeAckStart
  ? files.events.slice(decodeAckStart, decodeAckEnd) : "";
const prep = decodeAck.indexOf("preparation.await?");
const physicalAck = decodeAck.indexOf("self.acknowledge_decode_failure(failure)");
if (prep < 0 || physicalAck <= prep) {
  failures.push("Events must complete owner preparation before raw poison broker ACK");
}
requireText("Events derives identity from actual admitted group", decodeAck,
  "neutral_identity_from_source(&self.consumer_group, &failure.0)");
requireText("Events acknowledges only", files.events, "retrying acknowledgement only");
for (const forbidden of ["publish_poison(", "reserve_and_claim(", "mark_published("]) {
  forbidText("neutral ACK recovery cannot publish or claim", ackProtocol, forbidden);
}

for (const forbidden of [
  "move_to_dlq(",
  "reserve_and_claim",
  "mark_published",
  "project_consumed",
]) {
  forbidText("raw poison acknowledgement-only path", rawAckBody, forbidden);
}

for (const forbidden of [
  "tenant_id",
  "event_id",
  "ProfilePresentationService",
  "SocialGraphPrivacyReadPort",
  "project_consumed",
]) {
  forbidText("raw poison worker slice", rawFlow, forbidden);
}

if (failures.length > 0) {
  console.error("Iggy consumer poison receipt verification failed:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log(
  "Iggy consumer poison receipt verification passed: connector-owned migration registration, immutable private source identity, empty exact payload retention, source and UUID collision validation, retry/error classification independence, typed owner delivery, existing-result recovery with DLQ disabled, leased reserve, exact-byte publish, durable published-before-ack ordering, acknowledgement-only recovery, and no fabricated tenant/event/authorization state are locked.",
);
