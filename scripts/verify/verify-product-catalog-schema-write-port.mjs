#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

const declaration = read("crates/modules/rustok-product/ports/src/schema.rs");
const port = read("crates/modules/rustok-product/src/catalog_schema_write_port.rs");
const runtime = read("crates/modules/rustok-product/src/runtime.rs");
const lib = read("crates/modules/rustok-product/src/lib.rs");
const commerceMutations = read("crates/modules/rustok-commerce/src/graphql/mutations/catalog.rs");
const failures = [];

function requireText(source, text, label) {
  if (!source.includes(text)) failures.push(`${label}: missing ${text}`);
}

function forbidText(source, text, label) {
  if (source.includes(text)) failures.push(`${label}: forbidden ${text}`);
}

for (const required of [
  "pub trait ProductCatalogSchemaWritePort: Send + Sync",
  "async fn create_attribute(",
  "async fn create_attribute_option(",
  "async fn create_category(",
  "async fn create_schema(",
  "async fn create_schema_group(",
  "async fn create_category_group(",
  "async fn set_category_schema_mode(",
  "async fn bind_schema_attribute(",
  "async fn bind_category_attribute(",
  "async fn save_product_attribute_values(",
  "async fn clear_detached_product_attribute_values(",
 ]) {
  requireText(declaration, required, "portable Product schema write contract");
}
for (const required of [
  "impl ProductCatalogSchemaWritePort for ProductCatalogSchemaService",
  "require_policy(PortCallPolicy::write())",
  "Uuid::parse_str(context.tenant_id.as_str())",
  "Uuid::parse_str(context.actor.id.as_str())",
  '"product.schema_database_unavailable"',
  '"product.schema_validation"',
  'CommerceError::Core(error) => crate::error::core_port_error(&error)',
  'CommerceError::Conflict(_) => PortError::conflict(',
]) {
  requireText(port, required, "Product schema write owner port");
}

for (const forbidden of [
  "PortError::unavailable(\n            \"product.schema_database_unavailable\",\n            error.to_string()",
  "PortError::validation(\n            \"product.schema_validation\",\n            error.to_string()",
]) {
  forbidText(port, forbidden, "Product schema write public error safety");
}

for (const required of [
  "ProductCatalogSchemaWritePort",
  "schema_write_port: Option<Arc<dyn ProductCatalogSchemaWritePort>>",
  "schema_write_port: None",
  "runtime.schema_write_port = Some(Arc::new(schema_service.clone()));",
  "pub fn with_schema_write_port(",
  "pub fn schema_write_port(&self) -> Option<Arc<dyn ProductCatalogSchemaWritePort>>",
]) {
  requireText(runtime, required, "Product command runtime schema-write composition");
}

for (const required of [
  "mod catalog_schema_write_port;",
  "pub use catalog_schema_write_port::{",
  "ProductCatalogSchemaWritePort,",
  "scoped_caller_idempotency_key,",
]) {
  requireText(lib, required, "Product schema write public export");
}

forbidText(
  commerceMutations,
  "ProductCatalogSchemaService::new",
  "mounted Commerce schema writes must not regress to direct Product service construction",
);
for (const required of [
  "ProductCatalogSchemaWritePort",
  "selected_product_schema_write_port(",
  "product.schema_write_port_unavailable",
]) {
  requireText(commerceMutations, required, "mounted Commerce schema-write owner boundary");
}

if (failures.length) {
  console.error("Product catalog schema write port source verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log("✔ Product publishes the typed schema-write capability and mounted Commerce resolves it from host composition without direct Product service construction");
