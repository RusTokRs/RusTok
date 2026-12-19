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
  const absolutePath = path.join(repoRoot, relativePath);
  if (!existsSync(absolutePath)) {
    failures.push(`${relativePath}: required Product catalog service host file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireAll(source, markers, description) {
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${description}: missing ${marker}`);
  }
}

function requireOrder(source, markers, description) {
  let cursor = -1;
  for (const marker of markers) {
    const index = source.indexOf(marker, cursor + 1);
    if (index < 0) {
      failures.push(`${description}: missing or out-of-order ${marker}`);
      return;
    }
    cursor = index;
  }
}

function forbidAll(source, markers, description) {
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${description}: forbidden ${marker}`);
  }
}

const rootCargo = read("Cargo.toml");
const serviceRoot = "crates/modules/rustok-product";
const serviceCommand = "cargo run -p rustok-product --bin rustok-product-catalog-service --features service";
const cargo = read(`${serviceRoot}/Cargo.toml`);
const source = read(`${serviceRoot}/src/bin/service.rs`);
const readme = read(`${serviceRoot}/README.md`);
const registrySource = read("crates/modules/rustok-product/contracts/product-fba-registry.json");
const plan = read("crates/modules/rustok-product/docs/implementation-plan.md");

requireAll(rootCargo, ['"crates/modules/*"'], "workspace service discovery");
requireAll(cargo, [
  'name = "rustok-product"',
  'name = "rustok-product-catalog-service"',
  'path = "src/bin/service.rs"',
  'required-features = ["service"]',
  'rustok-product-ports/grpc-server',
  "rustok-api = { workspace = true, optional = true }",
  "rustok-outbox-storage = { workspace = true, optional = true }",
  "rustok-product-ports = { workspace = true, optional = true }",
  "rustok-telemetry = { workspace = true, optional = true }",
  "sea-orm = { workspace = true, optional = true }",
  'tonic = { workspace = true, optional = true, features = ["tls-ring"] }',
], "Product catalog service manifest");
forbidAll(cargo, [
  "axum",
  "async-graphql",
  "rustok-migrations",
  "rustok-commerce =",
  "rustok-commerce.workspace",
  "rustok-product-transport",
], "Product catalog service dependency boundary");
const productionManifest = cargo.split(/^\[dev-dependencies\]/m)[0];
forbidAll(productionManifest, ["rustok-outbox.workspace", "rustok-outbox ="], "Product service runtime dependencies");

requireAll(source, [
  "CatalogService::new(database, event_bus)",
  "database_publisher(&database).await?",
  "TransactionalEventBus::read_only()",
  "ProductCatalogGrpcService::new(provider.clone())",
  ".with_variant_identity_read_port(provider.clone())",
  ".with_attached_values_read_port(provider)",
  ".with_allowed_operations([ProductCatalogGrpcOperation::ReadAttachedValues])",
  ".with_attached_values_write_port(command_provider)",
  "ProductCatalogGrpcOperation::UpdateAttachedValues",
  "ProductCatalogGrpcOperation::DeleteAttachedValues",
  "ProductCatalogGrpcBearerInterceptor::from_bearer_token(",
  "PortActor::service(config.trusted_service_actor.clone())",
  "ProductCatalogReadServiceServer::with_interceptor(service, interceptor)",
  "config.command_authentication.map",
  "ProductCatalogGrpcBearerInterceptor::new(authentication)",
  ".add_optional_service(command_service)",
  ".with_allowed_operations(ProductCatalogGrpcOperation::COMMAND)",
  "Server::builder()",
  "ServerTlsConfig::new().identity(identity)",
], "Product owner gRPC host composition");
if (!/\.serve_with_incoming_shutdown\(\s*TcpIncoming::from\(listener\)\.with_nodelay\(Some\(true\)\),\s*shutdown_signal\(\)\s*,?\s*\)/.test(source)) {
  failures.push("Product owner gRPC host composition: pre-bound listener must enable TCP_NODELAY and preserve graceful shutdown");
}

requireAll(source, [
  'DATABASE_URL_ENV: &str = "RUSTOK_PRODUCT_CATALOG_DATABASE_URL"',
  'BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN"',
  'TRUSTED_SERVICE_ACTOR_ENV: &str = "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR"',
  'TLS_CERT_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH"',
  'TLS_KEY_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_KEY_PATH"',
  '"RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK"',
  'matches!(parsed.scheme(), "postgres" | "postgresql")',
  "bind.ip().is_loopback()",
  "TLS_CERT_PATH_ENV} and {TLS_KEY_PATH_ENV} must be configured together",
  "Product catalog service TLS is required unless explicit loopback plaintext is enabled",
], "Product service fail-closed configuration");
requireAll(source, [
  "entities::{Product, ProductVariant}",
  "EntityTrait",
  "REQUIRED_SCHEMA_TABLES: [&str; 4]",
  "product_index_refresh_causes",
  "async fn verify_required_schema(database: &DatabaseConnection)",
  "Product::find()",
  "ProductVariant::find()",
  'schema_preflight_error("products")',
  'schema_preflight_error("product_variants")',
  'schema_preflight_error("product_attached_localized_values")',
  "run platform migrations before starting the service",
  "Product catalog database schema preflight passed",
], "Product service schema preflight");
requireOrder(source, [
  "let database = connect_database(&config).await?;",
  "verify_required_schema(&database).await?;",
  "let commands_enabled = config.command_authentication.is_some();",
  "if commands_enabled {",
  "idempotency::verify_readable_schema(&database)",
  'schema_preflight_error("owner_operation_receipts")',
  "let (delivery, events) = database_publisher(&database).await?;",
  "Product catalog database schema preflight passed",
  "let mut server = Server::builder();",
  "TcpListener::bind(config.bind)",
  "Product catalog gRPC service listening",
], "Product service startup preflight order");
requireAll(source, [
  "struct RedactedSecret(String)",
  'formatter.write_str("[REDACTED]")',
  "database_target = %config.database_target",
  "options.sqlx_logging(false)",
  'map_err(|_| anyhow!("Product catalog PostgreSQL connection failed"))',
  "required_secret_env(BEARER_TOKEN_ENV)",
  "validate_service_actor(required_env(",
], "Product service secret and authority handling");
requireAll(source, [
  'service_name: "rustok-product-catalog-service".to_string()',
  "rustok_telemetry::init(telemetry_config)?",
  "rustok_telemetry::otel::shutdown().await",
  "tokio::signal::ctrl_c()",
  "SignalKind::terminate()",
  "Product catalog gRPC service shutdown requested",
], "Product service telemetry and shutdown");
requireAll(source, [
  "secrets_are_redacted_from_debug_output",
  "database_must_be_postgresql_and_debug_target_excludes_credentials",
  "required_schema_tables_belong_to_product",
  "plaintext_requires_explicit_loopback_bind",
  "tls_requires_certificate_and_key_as_a_pair",
  "trusted_service_actor_is_server_configured_and_bounded",
], "Product service source tests");
forbidAll(source, [
  "impl ProductCatalogReadPort",
  "ProductCatalogReadRuntime::in_process",
  "MigrationTrait",
  "Migrator::up",
  "CREATE TABLE",
  "ALTER TABLE",
  "axum::",
  "async_graphql",
  "OutboxTransport::new(",
  "SysEvents::find(",
  "NoopEvent",
  "InMemoryEvent",
  "println!",
  "database_url = %",
  "bearer_token = %",
  "bearer_token = ?",
], "Product service ownership and secret boundary");

requireAll(readme, [
  "## Standalone service configuration",
  "command service is registered only when both command variables are set",
  "does not run migrations at startup",
  "### Schema preflight",
  "products",
  "product_variants",
  "sys_events",
  "before tonic starts listening",
  "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH",
  "RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK=true",
  "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR",
  serviceCommand,
  "boundary_ready",
], "Product service deployment documentation");

let registry;
try {
  registry = JSON.parse(registrySource);
} catch (error) {
  failures.push(`Product FBA registry is invalid JSON: ${error.message}`);
}
if (registry) {
  if (registry.status !== "boundary_ready") {
    failures.push("Product must remain boundary_ready before service-host execution evidence");
  }
  const external = registry.external_transport ?? {};
  const expected = {
    provider_host_crate: "rustok-product",
    provider_host_source: "crates/modules/rustok-product/src/bin/service.rs",
    provider_host_binary: "rustok-product-catalog-service",
    provider_host_database: "postgresql",
    provider_host_event_transport: "Events database publisher",
    provider_host_transport_security: "tls_or_explicit_loopback",
    provider_host_authenticator: "ProductCatalogGrpcBearerInterceptor",
    provider_host_trusted_actor_env: "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR",
    provider_host_schema_preflight_order: "after_connect_before_owner_and_listener",
    provider_host_schema_preflight_status: "source_complete_execution_pending",
    provider_host_status: "source_complete_execution_pending",
  };
  for (const [key, value] of Object.entries(expected)) {
    if (external[key] !== value) {
      failures.push(`Product registry ${key} must be ${value}`);
    }
  }
  const expectedTables = ["products", "product_variants", "product_attached_localized_values", "product_index_refresh_causes"];
  if (JSON.stringify(external.provider_host_schema_preflight_tables) !== JSON.stringify(expectedTables)) {
    failures.push("Product registry provider_host_schema_preflight_tables drift");
  }
  if (JSON.stringify(external.provider_host_command_schema_preflight_tables) !== JSON.stringify(["owner_operation_receipts"])) {
    failures.push("Product registry provider_host_command_schema_preflight_tables drift");
  }
  if (
    registry.evidence?.grpc_service_host_verifier !==
    "scripts/verify/verify-product-catalog-grpc-service-host.mjs"
  ) {
    failures.push("Product registry must link the gRPC service-host verifier");
  }
}

requireAll(plan, [
  "standalone Product catalog service host is source-complete",
  "rustok-product-catalog-service",
  "Events publisher",
  "TLS-by-default",
  "schema preflight is source-complete",
  "products",
  "product_variants",
  "sys_events",
  "Schema-preflight execution evidence remains open",
  "host execution evidence remains open",
  "Product remains `boundary_ready`",
  serviceCommand,
  "verify-product-catalog-grpc-service-host.mjs",
], "Product service-host implementation plan");

if (failures.length > 0) {
  console.error("Product catalog gRPC service-host verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Product catalog gRPC service-host source verification passed");
