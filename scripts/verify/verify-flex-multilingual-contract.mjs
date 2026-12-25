import fs from "node:fs";
import path from "node:path";

const workspaceRoot = process.cwd();
const failures = [];

function readWorkspaceFile(relativePath) {
  return fs.readFileSync(path.join(workspaceRoot, relativePath), "utf8");
}

function expectContains(relativePath, expectedSnippet, description) {
  const content = readWorkspaceFile(relativePath);
  if (!content.includes(expectedSnippet)) {
    failures.push(`${relativePath}: expected ${description}`);
  }
}

function expectNotContains(relativePath, unexpectedSnippet, description) {
  const content = readWorkspaceFile(relativePath);
  if (content.includes(unexpectedSnippet)) {
    failures.push(`${relativePath}: found ${description}`);
  }
}

expectContains(
  "crates/utils/rustok-migrations/src/lib.rs",
  "m20260410_000001_cleanup_flex_attached_legacy_inline_metadata",
  "flex attached cleanup migration to be wired into the platform migrator",
);
expectContains(
  "crates/modules/flex/src/standalone.rs",
  "let resolved_localized = localized_data.and_then(|value| value.as_object().cloned());",
  "standalone entry view to resolve only parallel localized rows in owner crate",
);
expectNotContains(
  "crates/modules/flex/src/standalone.rs",
  "or_else(|| {\n                if legacy_localized.is_empty() {",
  "legacy inline localized fallback branch in standalone owner runtime",
);
for (const snippet of [
  "rustok_auth::user_flex::prepare_create(",
  "rustok_auth::user_flex::prepare_update_in_tx(",
  "rustok_auth::user_flex::read_on(",
  "rustok_auth::user_flex::persist_in_tx(",
  "rustok_auth::user_flex::clear_in_tx(",
]) {
  expectContains(
    "apps/server/src/services/flex_attached_values.rs",
    snippet,
    "server attached Flex adapter delegates to owner crate",
  );
}
for (const snippet of [
  'FlexDonorId("user".into())', "read_verified_exact_locale(",
  "read_verified_localized_batch(", "replace_verified_exact_locale(",
  "delete_verified_all_locales(",
]) {
  expectContains("crates/modules/rustok-auth/src/user_flex.rs", snippet,
    "Auth uses scoped native Flex proofs");
}
for (const snippet of ["flex::", "flex_attached_localized_values", ".begin(", ".commit("]) {
  expectNotContains("crates/modules/rustok-auth/src/user_flex.rs", snippet,
    "Auth must not select its own Flex implementation or transaction");
}
for (const snippet of [
  "fn prepare_write(",
  "fn split_definitions(",
  "fn split_by_locale(",
  "fn merge_patch(",
  "fn validate_schema(",
  "struct PreparedAttachedValuesWrite",
]) {
  expectContains(
    "crates/libs/rustok-core/src/field_schema/attached_values.rs",
    snippet,
    "owner-owned attached Flex payload helper",
  );
  expectNotContains(
    "apps/server/src/services/flex_attached_values.rs",
    snippet,
    "server-owned attached Flex payload helper",
  );
}
expectContains(
  "crates/modules/flex/src/attached.rs",
  "PreparedAttachedValuesWrite",
  "flex attached re-export of PreparedAttachedValuesWrite",
);
expectContains(
  "crates/libs/rustok-core/src/field_schema/attached_values.rs",
  ".get(candidate)",
  "attached display fallback to select only an explicitly admitted exact locale",
);
expectNotContains(
  "crates/libs/rustok-core/src/field_schema/attached_values.rs",
  "localized_by_locale.values().find",
  "arbitrary historical locale fallback in attached display",
);
expectContains(
  "crates/libs/rustok-core/src/field_schema/attached_values.rs",
  ".filter(|values| eligible(values))",
  "attached display fallback to skip rows without an active localized field",
);
expectNotContains(
  "crates/libs/rustok-core/src/field_schema/attached_values.rs",
  "first_available_localized_values",
  "first-available attached locale fallback in authoring",
);
expectContains(
  "crates/libs/rustok-core/src/field_schema/attached_values.rs",
  "FlexError::InvalidLocale(locale.to_string())",
  "attached authoring to reject an invalid locale instead of using a fallback",
);
expectContains(
  "apps/server/src/services/flex_standalone_service.rs",
  "Self::select_exact_entry_localization(items, &locale)",
  "standalone authoring to select an exact locale localization",
);
expectNotContains(
  "crates/modules/flex/src/attached.rs",
  "unwrap_or_else(|| Value::Object(legacy_localized.into_iter().collect()))",
  "legacy inline localized fallback in attached update path",
);
expectNotContains(
  "crates/modules/flex/src/attached.rs",
  "Some(legacy_localized)",
  "legacy inline localized fallback in attached read path",
);
expectContains(
  "crates/modules/flex/README.md",
  "Cleanup migrations remove residual inline locale-aware Flex payloads",
  "flex README to document migration-based cleanup",
);
expectContains(
  "crates/modules/flex/docs/README.md",
  "runtime path must not read donor/base-row inline localized JSON as a canonical fallback",
  "flex docs to ban inline localized runtime fallback",
);


// Accounting document annotations remain owner-local; only the schema authority is Flex.
const accountingAdapter = "apps/server/src/services/flex_attached_values.rs";
for (const snippet of ["rustok_accounting::document_fields::AccountingDocument", "lock_attached_translation_schema_in_tx("]) {
  expectNotContains(accountingAdapter, snippet, "transport bypasses selected Accounting/Flex participants");
}
for (const snippet of ["selected_accounting(self.accounting.as_ref())", ".verify(scope, actor, Some(locale))", ".verify(scope, actor, None)"]) {
  expectContains(accountingAdapter, snippet, "selected native Accounting proof before commit");
}
for (const snippet of [".read_on(tx,", ".lock_in_tx(tx,", "lease.verify(scope.tenant_id", ".clear_fields(tx, actor)", "AccountingAnnotationEditorProof"]) {
  expectContains("crates/modules/rustok-accounting/src/services/document_fields.rs", snippet, "owner-local annotation participant and selected schema admission");
}
for (const snippet of ["map(rustok_accounting::in_process_document_annotations_port)", "runtime_ctx.shared_insert(owner.clone())", "in_process_generic_schema_transaction_port"]) {
  expectContains("apps/server/src/services/module_event_dispatcher.rs", snippet, "one host-composed annotation owner and schema");
}
expectContains("crates/modules/rustok-accounting/src/graphql.rs", ".shared_get::<SharedAccountingDocumentAnnotationsPort<DatabaseTransaction>>()", "editor attribution uses the same selected owner");
expectContains("crates/modules/flex/src/schema_transaction.rs", "lock_field_definition_generation_in_tx(tx)", "schema port acquires the shared generation fence");
// Historical native writers observe before schema validation and confirm on
// their caller's transaction after owner effects. No direct shared-table SQL
// in donor runtimes; Product also pins its standalone projection revision.
function expectOrdered(relativePath, start, end, markers) {
  const source = readWorkspaceFile(relativePath);
  const first = source.indexOf(start);
  const last = end === null ? source.length : source.indexOf(end, first + start.length);
  if (first < 0 || last < first) {
    failures.push(relativePath + ": missing schema fence operation " + start);
    return;
  }
  const operation = source.slice(first, last);
  let previous = -1;
  for (const marker of markers) {
    const next = operation.indexOf(marker, previous + 1);
    if (next < 0) {
      failures.push(relativePath + ": schema fence order invalid in " + start + ": " + marker);
      return;
    }
    previous = next;
  }
}
const orderOwner = "crates/modules/rustok-order/src/services/order.rs";
const topicOwner = "crates/modules/rustok-forum/src/services/topic.rs";
for (const [owner, schema, end] of [
  [orderOwner, "load_order_custom_fields_schema", "pub fn new("],
  [topicOwner, "load_topic_custom_fields_schema", "async fn find_topic_for_update_in_tx"],
]) {
  expectOrdered(owner, "async fn update_flex_attached_values_in_tx", "async fn delete_flex_attached_values_in_tx",
    ["FieldSchemaGeneration::observe_in_tx", schema, "replace_verified_exact_locale", "verify_before_commit"]);
  expectOrdered(owner, "async fn delete_flex_attached_values_in_tx", end,
    ["FieldSchemaGeneration::observe_in_tx", schema, "delete_verified_all_locales", "verify_before_commit"]);
  expectNotContains(owner, "flex_field_definition_cache_generation", "direct donor generation storage access");
}
expectOrdered(orderOwner, "async fn create_order_with_channel_internal", "pub async fn get_order(",
  ["FieldSchemaGeneration::observe_in_tx", "prepare_order_custom_fields_for_create", "verify_before_commit", "txn.commit()"]);
expectOrdered(topicOwner, "async fn create_with_audience_authorization", "async fn update_with_inline_relations",
  ["FieldSchemaGeneration::observe_in_tx", "prepare_topic_custom_fields_for_create", "verify_before_commit", "txn.commit()"]);
expectOrdered(topicOwner, "async fn update_with_inline_relations", "fn validate_normalized_topic_tags",
  ["FieldSchemaGeneration::observe_in_tx", "prepare_topic_custom_fields_for_update", "verify_before_commit", "txn.commit()"]);
const imported = "crates/modules/rustok-forum/src/services/import_write.rs";
for (const [start, end] of [["async fn apply_prepared_tombstone_batch", "async fn apply_prepared_batch"], ["async fn apply_prepared_batch", null]]) {
  expectOrdered(imported, start, end,
    ["FieldSchemaGeneration::observe_in_tx", "insert_import_topic_in_tx", "verify_before_commit", "txn.commit()"]);
}
for (const [kind, ownerFile, start] of [
  ["fork", "topic_fork/implementation.rs", "async fn fork_reply_branch"],
  ["split", "topic_split.rs", "async fn split_selected_replies"],
]) {
  expectOrdered("crates/modules/rustok-forum/src/services/" + ownerFile, start, null,
    ["FieldSchemaGeneration::observe_in_tx", "prepare_topic_custom_fields_for_create", "persist_topic_localized_in_tx", "verify_before_commit", "txn.commit()"]);
  expectContains("crates/modules/rustok-forum/src/graphql/topic_" + kind + "_mutation.rs",
    ".with_flex_runtime(runtime.flex_runtime())", "derived topic uses selected Flex runtime");
}
const productCommands = "crates/modules/rustok-product/src/services/catalog/commands.rs";
for (const [start, end, prepare] of [
  ["async fn create_product(", "async fn update_product(", "prepare_product_custom_fields_and_schema_for_create"],
  ["async fn update_product(", "async fn publish_product(", "prepare_product_custom_fields_and_schema_for_update"],
]) {
  expectOrdered(productCommands, start, end, ["observe_write_in_tx", prepare, "verify_before_commit", "txn.commit()"]);
}
const productAttached = "crates/modules/rustok-product/src/services/catalog/attached_values.rs";
for (const [start, end] of [
  ["async fn update_attached_values_in_owner", "async fn delete_attached_values_in_owner"],
  ["async fn delete_attached_values_in_owner", "struct AttachedValuesWriteError"],
]) {
  expectOrdered(productAttached, start, end, ["observe_write_in_tx", ".load(", "publish_product_update"]);
}
expectOrdered(productAttached, "async fn publish_product_update", "fn attached_values_error",
  ["publish_in_tx", "verify_before_commit", "txn.commit()"]);
for (const marker of ["FieldSchemaGeneration::observe_in_tx", "projected_revision_in_tx", " FOR SHARE", "verify_before_commit"]) {
  expectContains("crates/modules/rustok-product/src/services/flex_schema_projection.rs", marker, "native/projected write fence");
}
expectContains("crates/modules/flex/src/attached_translation_guard.rs", "generation::lock_exclusive_in_tx(txn)", "same shared generation lock protocol");

// A capability never assigns an owner or table from a built-in donor list.
for (const file of [
  "src/entity_type.rs", "src/graphql/mod.rs", "src/attached_field_read.rs",
  "src/versioned_schema_read.rs", "src/bin/service.rs", "src/schema_transaction.rs",
  "src/generic_attached_port.rs", "src/attached_values_port.rs",
  "ports/src/generic_attached.rs", "ports/src/attached_values.rs", "ports/src/grpc/server.rs",
]) {
  const source = readWorkspaceFile("crates/modules/flex/" + file).split("#[cfg(test)]")[0];
  for (const forbidden of [
    "attached_donor_module_slug", "FlexProductSchemaReadService",
    "PRODUCT_ENTITY_TYPE", "ACCOUNTING_DOCUMENT_ENTITY_TYPE",
    "TAXONOMY_CATEGORY_ENTITY_TYPE", "USER_ENTITY_TYPE", "ORDER_ENTITY_TYPE", "TOPIC_ENTITY_TYPE",
    "product_field_definitions", "flex_product_attached_schema_revisions",
    "RUSTOK_FLEX_PRODUCT_SCHEMA_", 'PortActor::service("product.',
    'unwrap_or_else(|| "user"',
  ]) {
    if (source.includes(forbidden)) failures.push(file + ": Flex capability contains a fixed owner binding " + forbidden);
  }
}
for (const module of ["auth", "product", "order", "forum", "taxonomy", "accounting"]) {
  expectContains("crates/modules/rustok-" + module + "/src/module.rs",
    "registering_module_slug()", "owner declares its own selected Flex identity");
  expectContains("crates/modules/rustok-" + module + "/src/module.rs",
    ".declare(flex_ports::FlexDonorDescriptor", "owner declares its storage profile");
}
if (failures.length > 0) {
  console.error("flex multilingual contract drift detected:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("OK  flex multilingual contract");
