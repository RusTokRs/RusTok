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
  "FlexHistoricalDonor::User", "read_verified_exact_locale(",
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
  "or_else(|| localized_by_locale.values().find(|values| eligible(values)))",
  "attached display fallback to select a stored row with an active localized field",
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

if (failures.length > 0) {
  console.error("flex multilingual contract drift detected:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("OK  flex multilingual contract");
