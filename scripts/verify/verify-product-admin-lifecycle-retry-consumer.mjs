#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

const lib = read("crates/modules/rustok-product/admin/src/lib.rs");
const facade = read("crates/modules/rustok-product/admin/src/transport/retry.rs");
const transportRoot = read("crates/modules/rustok-product/admin/src/transport.rs");
const adapter = read("crates/modules/rustok-product/admin/src/transport/product_lifecycle_graphql.rs");
const identity = read("crates/modules/rustok-product/admin/src/lifecycle_retry_identity.rs");
const commerce = read("crates/modules/rustok-commerce/src/graphql/mutations/catalog.rs");
const failures = [];

function requireText(source, text, label) {
  if (!source.includes(text)) failures.push(`${label}: missing ${text}`);
}

function forbidText(source, text, label) {
  if (source.includes(text)) failures.push(`${label}: forbidden ${text}`);
}

// The lifecycle retry facade is mounted as the `transport` module; its GraphQL
// lifecycle adapter is declared inside that module tree.
requireText(lib, "pub mod transport;", "Product Admin active transport wiring");
for (const required of ["pub mod product_lifecycle_graphql;", "pub mod retry;"]) {
  requireText(transportRoot, required, "Product Admin lifecycle transport wiring");
}

for (const required of [
  "ProductAdminLifecycleRetryIdentity",
  "ProductAdminLifecycleOperation::CreateProduct",
  "ProductAdminLifecycleOperation::UpdateProduct",
  "ProductAdminLifecycleOperation::ChangeStatus",
  "ProductAdminLifecycleOperation::DeleteProduct",
  "OnceLock<Mutex<HashMap<String, RetryIdentity>>>",
  ".idempotency_key_for(operation, &intent)",
  "finish_lifecycle_result(&slot, &idempotency_key, result)",
  "clear_lifecycle_identity_if_current(slot, idempotency_key)",
  "identity.clear_if_key_matches(idempotency_key)",
  'extensions.outcome.as_deref() == Some("rejected")',
  "extensions.retryable == Some(false)",
  "product_lifecycle_graphql::create_product(",
  "product_lifecycle_graphql::update_product(",
  "product_lifecycle_graphql::change_product_status(",
  "product_lifecycle_graphql::delete_product(",
]) {
  requireText(facade, required, "Product Admin lifecycle retry consumer facade");
}

requireText(identity, "pub(crate) fn clear_if_key_matches(&mut self, idempotency_key: &str)", "published retry identity contract");
requireText(identity, "pending.operation == operation", "published retry identity operation match");
requireText(identity, "&pending.intent == intent", "published retry identity exact-intent match");

for (const required of [
  "$idempotencyKey: String!",
  "createProduct(idempotencyKey: $idempotencyKey, input: $input)",
  "updateProduct(idempotencyKey: $idempotencyKey, id: $id, input: $input)",
  "deleteProduct(idempotencyKey: $idempotencyKey, id: $id)",
  '#[serde(rename = "idempotencyKey")]\n    idempotency_key: String',
  "PRODUCT_ADMIN_MUTATION_GRAPHQL_BOUNDARY",
  "PRODUCT_ADMIN_HTTP_PUBLIC_MESSAGE",
  "PRODUCT_ADMIN_GRAPHQL_PUBLIC_MESSAGE",
]) {
  requireText(adapter, required, "Product Admin retry-aware lifecycle GraphQL adapter");
}

forbidText(adapter, "compatibility-", "Product Admin explicit retry caller");
forbidText(adapter, "Option<String>\n    idempotency_key", "Product Admin explicit retry caller");

for (const required of [
  "idempotency_key: String",
  "Product mutation idempotency key must not be empty",
  "MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH: usize = 191",
  ".with_idempotency_key(scoped_key)",
]) {
  requireText(commerce, required, "mounted GraphQL mandatory idempotency contract");
}
for (const forbidden of [
  "idempotency_key: Option<String>",
  "Product mutation idempotency key is required",
  "using one-request compatibility identity",
  "compatibility-{}",
  "Product GraphQL lifecycle caller omitted idempotency key",
]) {
  forbidText(commerce, forbidden, "mounted GraphQL mandatory idempotency contract");
}

if (failures.length) {
  console.error("Product Admin lifecycle retry consumer source verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log("✔ Product Admin lifecycle callers retain retry identity and mounted Commerce exposes non-null Product lifecycle idempotency with no compatibility path");
