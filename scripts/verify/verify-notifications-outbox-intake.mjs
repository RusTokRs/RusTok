#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const absolute = path.join(repoRoot, relativePath);
  if (!existsSync(absolute)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  return readFileSync(absolute, "utf8");
}
function requireText(source, marker, message) {
  if (!source.includes(marker)) failures.push(message);
}
function requireOrder(source, markers, message) {
  let previous = -1;
  for (const marker of markers) {
    const index = source.indexOf(marker, previous + 1);
    if (index < 0 || index <= previous) {
      failures.push(`${message}: missing or out-of-order marker ${marker}`);
      return;
    }
    previous = index;
  }
}
function reject(source, pattern, message) {
  if (pattern.test(source)) failures.push(message);
}

const contract = JSON.parse(read(
  "crates/modules/rustok-notifications/contracts/notifications-outbox-intake.json",
) || "{}");
const receiptMigration = read(contract.receipt_migration ?? "");
const rejectionMigration = read(contract.rejection_migration ?? "");
const owner = read(contract.owner_driver ?? "");
const server = read(contract.server_worker ?? "");
const decoder = read(contract.decoder_adapter ?? "");
const serverProduction = server.split("#[cfg(test)]")[0];
const eventsSource = read(contract.events_source ?? "");
const sourcePort = read(contract.source_port ?? "");
const bootstrap = read(contract.bootstrap ?? "");
const forumProvider = read(contract.forum_provider ?? "");
const library = read("crates/modules/rustok-notifications/src/lib.rs");
const manifest = read("crates/modules/rustok-notifications/Cargo.toml");
const test = read(contract.tests?.[0] ?? "");

if (contract.slice !== "NOTIFY-03D" || contract.schema_version !== 4) {
  failures.push("outbox intake contract must identify hardened NOTIFY-03D schema 4");
}
for (const [field, expected] of [
  ["mutates_general_relay_state", false],
  ["requires_relay_dispatched_status", false],
  ["reads_producer_private_tables", false],
  ["owner_imports_event_or_outbox_crates", false],
  ["source_owned_by_events", true],
  ["owner_reads_source_table_directly", false],
  ["owner_injects_terminal_id_subqueries", true],
  ["decoder_injected_by_executable_host", true],
  ["host_uses_distribution_decoder", true],
  ["historical_claims_independent_of_producer_runtime_membership", true],
  ["rejection_has_cross_module_foreign_key", false],
  ["permanent_failure_quarantined", true],
  ["retryable_failure_has_no_terminal_record", true],
  ["accepted_and_rejected_mutually_exclusive", true],
  ["postgres_terminal_outcome_advisory_lock", true],
]) {
  if (contract.intake?.[field] !== expected) {
    failures.push(`unexpected intake contract value for ${field}`);
  }
}
if (contract.runtime?.default_enabled !== false) {
  failures.push("outbox intake must remain disabled by default");
}
for (const [field, expected] of [
  ["registers_before_retention_worker", true],
  ["complete_decoder_claim_set_required", true],
  ["missing_registered_claim_rejects_before_new_registration", true],
  ["terminal_receipt_and_outbox_ack_same_transaction", true],
  ["startup_backfills_existing_terminal_receipts", true],
  ["retryable_failure_acknowledged", false],
  ["outbox_reads_notification_owned_tables", false],
  ["server_uses_events_acknowledgement_adapter", true],
]) {
  if (contract.retention?.[field] !== expected) {
    failures.push(`unexpected retention contract value for ${field}`);
  }
}
if (contract.selection?.default_batch_size !== 32 || contract.selection?.maximum_batch_size !== 64) {
  failures.push("outbox intake batch bounds must remain 32/64");
}
if (contract.selection?.anti_joins_receipts !== true || contract.selection?.anti_joins_rejections !== true) {
  failures.push("selection must exclude both terminal outcome tables");
}

for (const marker of [
  "notification_outbox_intake_receipts",
  "outbox_event_id UUID PRIMARY KEY",
  "FOREIGN KEY (tenant_id, source_inbox_id)",
  "source_revision > 0",
]) {
  requireText(receiptMigration, marker, `receipt migration is missing ${marker}`);
}
for (const marker of [
  "notification_outbox_intake_rejections",
  "notification_outbox_intake_receipt_terminal_guard_insert",
  "notification_outbox_intake_rejection_terminal_guard_insert",
  "pg_advisory_xact_lock",
  "RAISE(ABORT",
]) {
  requireText(rejectionMigration, marker, `rejection migration is missing ${marker}`);
}
reject(
  rejectionMigration,
  /REFERENCES\s+sys_events|FOREIGN KEY\s*\(outbox_event_id\)/,
  "quarantine migration must not require an Outbox-owned table",
);

for (const marker of [
  "pub trait NotificationOutboxEnvelopeDecoder",
  "NotificationOutboxEnvelopeRecord",
  "NotificationOutboxIntakeOutcome",
  "notification_outbox_intake_receipts",
  "notification_outbox_intake_rejections",
  "SqlEventIntakeSource",
  "vec![receipts, rejections]",
  ".lock_committed_event(&txn, outbox_event_id)",
  "source_inbox::Entity::insert",
  "intake_receipt::Entity::insert",
  "persist_rejection",
  ".decode_source(&envelope)",
  "ensure_receipt_identity(&existing, outbox_event_id, &source_event)",
  "error.is_retryable()",
  "NotificationOutboxIntakeReceiptPort",
  "acknowledge_outbox_event_in_transaction",
  "terminal_outbox_event_ids_after",
  "pub struct NotificationEventIntake",
  "pg_try_advisory_xact_lock",
]) {
  requireText(owner, marker, `Notifications outbox intake owner is missing ${marker}`);
}
const directIntake = owner.slice(owner.indexOf("pub async fn process_event("));
requireOrder(
  directIntake,
  ["self.begin_event(event_id).await?", ".process_in_transaction(&txn, identity,", "txn.commit().await?"],
  "delivered event intake must commit the owner outcome before returning",
);
requireOrder(
  owner,
  ["source_inbox::Entity::insert", "intake_receipt::Entity::insert"],
  "accepted receipts must point to the owner inbox",
);
reject(
  owner,
  /rustok_events|rustok_outbox|rustok_forum::|forum_domain_event::|forum_topic::|forum_user_mention::/,
  "Notifications owner must not decode platform envelopes or read producer state",
);
reject(
  owner,
  /SysEventStatus|outbox_event::ActiveModel|outbox_event::Entity::update|Column::Status\.eq/,
  "Notifications intake must not gate on or mutate relay status",
);

reject(owner, /table_name\s*=\s*"sys_events"|outbox_event::/, "Notifications must not query the concrete event source");
requireText(sourcePort, "pub trait SqlEventIntakeSource", "committed SQL event source port is missing");
for (const marker of [
  "impl SqlEventIntakeSource for OutboxIntakeSource",
  "Column::Id.not_in_subquery(ids)",
  "Column::CreatedAt.gt(cursor.created_at.clone())",
  "order_by_asc(Column::CreatedAt)",
  "order_by_asc(Column::Id)",
  "LockType::Update, LockBehavior::Nowait",
  "OutboxConsumer::acknowledge_in_transaction",
  ".register_complete_required_event_types(consumer_key, event_types)",
]) {
  requireText(eventsSource, marker, `Events intake adapter is missing ${marker}`);
}
reject(server, /rustok_outbox::|rustok_outbox_storage::/, "server intake must use Events, not a concrete Outbox crate");

for (const marker of [
  "OutboxIntakeSource::new",
  "OutboxIntakeSource::acknowledge_in_transaction",
  "notification_intake_decoder()",
  "Arc<dyn CanonicalNotificationIntakeDecoder>",
  "Arc<dyn NotificationOutboxEnvelopeDecoder>",
  "ContractEventEnvelope",
  "self.decoder.accepts_event_type(",
  "self.decoder.decode_contract(envelope)",
  "let accepted_event_types = decoder.accepted_event_types()",
  "NotificationOutboxIntakeOutcome::Accepted",
  "NotificationOutboxIntakeOutcome::Rejected",
  "RUSTOK_NOTIFICATIONS_OUTBOX_INTAKE_ENABLED",
  "runs_background_workers()",
  "StopHandle",
  ".register_complete_required_event_types(",
  "with_notification_event_intake",
  ".process_source_event(",
  "with_receipt_port",
  "terminal_outbox_event_ids_after",
  "acknowledge_existing",
]) {
  requireText(server, marker, `server outbox intake worker is missing ${marker}`);
}
// The compatibility adapter owns the complete historical claim set for both
// durable transports. Neither the server nor Notifications domain intake
// can reintroduce producer-specific mapping or membership filtering.
reject(
  serverProduction,
  /forum\.topic\.|forum\.mention\.|messenger\.message\.|ContractEventPayload::|DomainEvent::|messenger_message_source_id/,
  "server intake must not know individual producer event types or payloads",
);
for (const marker of [
  "LegacyNotificationEnvelopeDecoder",
  "pub trait CanonicalNotificationIntakeDecoder: NotificationOutboxEnvelopeDecoder",
  "Arc<dyn CanonicalNotificationIntakeDecoder>",
  "HISTORICAL_NOTIFICATION_EVENT_TYPES",
  "ContractEventPayload::ForumMention",
  "ForumMentionEvent::UserMentionAdded",
  "DomainEvent::ForumTopicCreated { topic_id",
  "DomainEvent::ForumTopicReplied { reply_id",
  "messenger_message_source_id(*conversation_id, revision)",
  ".with_previous_id(*conversation_id)",
  "envelope.id() != record.outbox_event_id",
  "envelope.event_type() != record.event_type",
  "Some(record.schema_version)",
  "HISTORICAL_NOTIFICATION_EVENT_TYPES.contains(&event_type)",
]) {
  requireText(decoder, marker, `historical intake adapter is missing ${marker}`);
}
const decoderProduction = decoder.split("#[cfg(test)]")[0];
if (!/HISTORICAL_NOTIFICATION_EVENT_TYPES\s*\.map\(str::to_string\)\s*\.to_vec\(\)/.test(decoderProduction)) {
  failures.push("Outbox claims must use the same historical list as Iggy");
}
reject(
  decoderProduction,
  /rustok_forum::|rustok_messenger::|feature\s*=\s*"mod-(forum|messenger)"|ModuleRegistry/,
  "historical claims must not depend on installed producer runtime crates",
);
const historicalConstants = new Map(
  [...decoderProduction.matchAll(/const ((?:FORUM|MESSENGER)_[A-Z_]+): &str = "(.*?)";/g)]
    .map((m) => [m[1], m[2]]),
);
const claimDeclaration = /const HISTORICAL_NOTIFICATION_EVENT_TYPES: \[&str; 4\] = \[([\s\S]*?)\];/.exec(decoderProduction);
const historicalTypes = (claimDeclaration?.[1] ?? "").split(",").map((name) => name.trim())
  .filter(Boolean).map((name) => historicalConstants.get(name)).sort();
const contractTypes = Object.keys(contract.supported_envelopes ?? {}).sort();
if (JSON.stringify(historicalTypes) !== JSON.stringify(contractTypes) || historicalTypes.length !== 4) {
  failures.push("historical Notification declaration vocabulary drift");
}
if (contract.supported_envelopes?.["messenger.message.dispatched"]?.source_event_identity !== "messenger_message_source_id(conversation_id, message_id)" ||
    contract.supported_envelopes?.["messenger.message.dispatched"]?.legacy_source_event_identity !== "conversation_id") {
  failures.push("Messenger replay compatibility identity must match the decoder");
}

requireOrder(
  bootstrap,
  [
    "bootstrap_app_runtime",
    "start_notification_outbox_intake_if_enabled",
    "start_notification_fanout_worker_if_ready",
    "start_notification_candidate_worker_if_ready",
    "connect_runtime_workers_with_runtime(runtime_ctx.clone())",
  ],
  "notification worker bootstrap order is invalid",
);

for (const marker of [
  "NotificationOutboxEnvelopeDecoder",
  "NotificationOutboxIntakeOutcome",
  "NotificationEventIntake",
]) {
  requireText(library, marker, `Notifications facade is missing ${marker}`);
}
reject(manifest.split("[dev-dependencies]")[0], /rustok-events|rustok-outbox|rustok-api\.workspace/, "production owner manifest must remain transport-neutral");
requireText(test, "OutboxIntakeSource::new", "SQLite intake tests must exercise the actual Events source adapter");

for (const marker of [
  "terminal_intake_receipt_and_outbox_ack_commit_atomically",
  "delivered_events_share_owner_receipts_without_an_outbox_table",
  "changed_source_key_reuses_exact_historical_receipts_and_accepts_new_revisions",
  "test_outbox_consumer_receipts",
  "accepted_and_permanent_invalid_envelopes_leave_no_head_of_line_blocker",
  "assert_eq!(first.accepted, 31)",
  "assert_eq!(first.rejected, 1)",
  "changed accepted envelope must fail semantic replay",
  "NOTIFICATION_SOURCE_IDENTITY_CONFLICT",
  "NotificationOutboxIntakeOutcome::Rejected",
  "retryable event remains claimable",
]) {
  requireText(test, marker, `outbox intake SQLite evidence is missing ${marker}`);
}
for (const marker of [
  "AggregateId.eq(event.event_id())",
  "requested_revision != persisted.sequence_no",
  "TOPIC_CREATED_TYPE if persisted.schema_version == 1 => 1",
]) {
  requireText(forumProvider, marker, `Forum source compatibility is missing ${marker}`);
}

if (failures.length > 0) {
  console.error("Notifications outbox intake verification failed:\n");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log("Notifications hardened outbox intake boundary verified.");
