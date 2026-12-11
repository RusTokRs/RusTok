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

function reject(source, pattern, message) {
  if (pattern.test(source)) failures.push(message);
}

const contractPath = "crates/modules/rustok-forum/src/mentions.rs";
const errorPath = "crates/modules/rustok-forum/src/error.rs";
const libPath = "crates/modules/rustok-forum/src/lib.rs";
const testPath = "crates/modules/rustok-forum/tests/mention_contract.rs";
const planPath = "crates/modules/rustok-forum/docs/implementation-plan.md";
const crateApiPath = "crates/modules/rustok-forum/CRATE_API.md";

const contract = read(contractPath);
const error = read(errorPath);
const lib = read(libPath);
const tests = read(testPath);
const plan = read(planPath);
const crateApi = read(crateApiPath);

for (const marker of [
  "FORUM_MAX_MENTION_TARGETS_PER_REVISION: usize = 32",
  "FORUM_MAX_QUOTE_REFERENCES_PER_REVISION: usize = 32",
  "use serde::Serialize;",
  "RichTextDocument",
  "RichTextNode",
  "document: &RichTextDocument",
  "collect_document_mentions",
  "normalize_profile_handle(",
  "ProfileMentionReader",
  "find_mention_targets(",
  "profile.tenant_id != tenant_id",
  "profile.handle != requested_handle",
  "ForumRevisionIdentity",
  "impl ForumQuoteReference",
  "pub fn new(target: ForumContentTarget, revision_id: i64)",
  "resolved: ForumResolvedMentions",
  "diff_forum_mentions",
  "Forum mention replay changed an existing revision projection",
  "source: current.source().clone()",
  "pub fn event_candidates(&self)",
  "pub fn added_users(&self)",
]) {
  requireText(contract, marker, `${contractPath}: missing required contract marker ${marker}`);
}

requireText(
  error,
  "MentionTargetUnavailable,",
  `${errorPath}: field-free mention target error is missing`,
);
requireText(
  error,
  '"FORUM_MENTION_TARGET_UNAVAILABLE"',
  `${errorPath}: stable mention target code is missing`,
);
reject(
  error,
  /MentionTargetUnavailable\s*\{/,
  `${errorPath}: safe mention target error must not retain requested identifiers`,
);
// The module is assembled from two included files and re-exported by name, so pin that the module
// is public and that the mention contracts reach the crate root - not one declaration shape.
requireText(lib, "pub mod mentions", `${libPath}: mention module is not public`);
for (const exportName of [
  "ForumMentionPolicy",
  "ForumMentionRevisionProjection",
  "ForumQuoteReference",
  "diff_forum_mentions",
]) {
  requireText(lib, exportName, `${libPath}: mention contract ${exportName} is not exported`);
}

for (const marker of [
  "canonical_extraction_ignores_code_and_email_addresses",
  "canonical_extraction_reads_structural_text_nodes",
  "profile_resolution_is_tenant_scoped_and_fail_closed",
  "manual candidate construction must enforce audience permission",
  "revision_diff_emits_only_new_targets_and_replay_is_immutable",
  "identical revision replay must be idempotent",
  "quote_references_are_revision_bound_deduplicated_and_non_recursive",
]) {
  requireText(tests, marker, `${testPath}: missing contract coverage ${marker}`);
}

reject(
  contract,
  /rustok_notifications|NotificationSource|notification_source|publish_in_tx|DomainEvent/,
  `${contractPath}: FORUM-12A must not call notification or event delivery`,
);
reject(
  contract,
  /rustok_profiles::|ProfileService::|ProfileRecord|profile::Entity/,
  `${contractPath}: mention resolution must use the public ProfileMentionReader boundary`,
);
reject(
  contract,
  /sea_orm|ActiveModel|Entity::/,
  `${contractPath}: FORUM-12A must not add persistence before the owner migration slice`,
);
reject(
  contract,
  /\bDeserialize\b/,
  `${contractPath}: bounded mention contracts must not bypass constructors through Deserialize`,
);
reject(
  contract,
  /\bpub\s+(?:added|removed|unchanged)_(?:users|audiences)\s*:/,
  `${contractPath}: mention diff collections must remain immutable`,
);
reject(
  contract,
  /\bpub\s+(?:tenant_id|revision_id|kind|id|user_id|handle|source|target)\s*:/,
  `${contractPath}: validated mention DTO fields must remain constructor-only`,
);

requireText(
  plan,
  "Shared richtext storage and server projection are live",
  `${planPath}: canonical Forum richtext cutover is not recorded`,
);
requireText(
  crateApi,
  "ForumMentionRevisionProjection",
  `${crateApiPath}: mention revision contract is not documented`,
);
requireText(
  crateApi,
  "ForumQuoteReference",
  `${crateApiPath}: quote revision contract is not documented`,
);

if (failures.length > 0) {
  console.error("forum mention contract verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("forum mention contract verification passed");
