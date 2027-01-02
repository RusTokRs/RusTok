import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { inspectEffects, inspectEffectOwnership } from "./verify-forum-moderation-effect-postgres-contract.mjs";

const adapter = readFileSync(new URL("../../crates/modules/rustok-forum/src/moderation_subject.rs", import.meta.url), "utf8");
const publication = readFileSync(new URL("../../crates/modules/rustok-forum/src/services/reply_publication.rs", import.meta.url), "utf8");
function mutate(source, helper, before, after) {
  const start = source.indexOf(`async fn ${helper}(`);
  assert.ok(start >= 0);
  const at = source.indexOf(before, start);
  assert.ok(at >= 0, before);
  return source.slice(0, at) + after + source.slice(at + before.length);
}
test("trusted effects guard accepts the current adapter and shared owner", () => {
  assert.deepEqual(inspectEffects(adapter, publication), []);
});
for (const [name, helper, before, after, error] of [
  ["separate counter path", "apply_reply_non_public_status_effect_in_tx", "apply_publication_change_in_tx", "old_counter_path", "hide/reject effects"],
  ["missing topic invalidation", "apply_reply_non_public_status_effect_in_tx", "publish_forum_topic_projection_on_postgres_in_tx", "missing_projection", "hide/reject effects"],
  ["missing removal invalidation", "apply_reply_removed_effect_in_tx", "publish_forum_topic_projection_on_postgres_in_tx", "missing_projection", "removed effects"],
  ["missing category fence", "lock_active_subject_and_revision", "lock_category_tree_in_tx", "missing_fence", "adapter admission"],
  ["missing platform writer reservation", "execute_apply", "begin_storage_write(&self.db)", "missing_writer", "adapter writer and receipt"],
  ["missing receipt completion", "execute_apply", "idempotency::complete", "missing_receipt", "adapter writer and receipt"],
  ["missing awaited rollback", "execute_apply", "transaction.rollback", "missing_rollback", "adapter writer and receipt"],
  ["missing moved-parent check", "lock_active_subject_and_revision", "reply.topic_id != parent_topic_id", "false", "adapter admission"],
  ["missing solution scope", "lock_subject_parent_scopes_in_tx", "lock_topic_solution_scopes_in_tx", "missing_scope", "parent lock order"],
]) {
  test(`trusted effects guard rejects ${name}`, () => {
    const changed = mutate(adapter, helper, before, after);
    assert.ok(inspectEffects(changed, publication).some((failure) => failure.includes(error)));
  });
}
for (const marker of [
  "application.validate().is_err()",
  "application.decision_id != command.decision_id",
  "application.subject != command.subject",
  "application.applied_revision != command.subject.revision",
]) {
  test(`trusted effects guard rejects removal of ${marker}`, () => {
    assert.ok(adapter.includes(marker));
    assert.ok(inspectEffects(adapter.replace(marker, "false"), publication).some((failure) => failure.includes("exact replay identity")));
  });
}
for (const [name, before] of [
  ["accepted solution cleanup", "forum_solution::Entity::delete_many()"],
  ["archived counter exemption", "return Ok(topic.category_id)"],
  ["combined member accounting", "adjust_reply_publication_counts_in_tx"],
]) {
  test(`trusted effects guard requires ${name}`, () => {
    assert.ok(publication.includes(before));
    assert.ok(inspectEffects(adapter, publication.replace(before, "missing_effect")).some((failure) => failure.includes("shared publication effects")));
  });
}


const fixture = readFileSync(new URL("../../crates/modules/rustok-forum/tests/moderation_effect_contract_postgres.rs", import.meta.url), "utf8");
test("each effect scenario has independent supervised ownership", () => {
  assert.deepEqual(inspectEffectOwnership(fixture), []);
});
for (const [label, before, after, failure] of [
  ["explicit admission", '#[ignore = "requires an explicitly disposable PostgreSQL admin database"]', "", "missing supervised effect entrypoint"],
  ["independent fixture", 'with_owned_postgres_forum_db("effect_remove"', 'with_owned_postgres_forum_db("effect_reject"', "missing supervised effect entrypoint"],
  ["real transport", "assert!(transport.supports_transactional_writes())", "assert!(true)", "real transactional Outbox"],
  ["canonical tenant event scope", "AND tenant_id = '{}'", "AND payload->>'tenant_id' = '{}'", "legacy fixture/event path"],
]) {
  test(`effect fixture guard rejects missing ${label}`, () => {
    assert.ok(fixture.includes(before));
    assert.ok(inspectEffectOwnership(fixture.replace(before, after)).some((message) => message.includes(failure)));
  });
}
