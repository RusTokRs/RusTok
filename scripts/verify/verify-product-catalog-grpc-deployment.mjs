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
    failures.push(`${relativePath}: required Product catalog deployment file is missing`);
    return "";
  }
  return readFileSync(absolutePath, "utf8");
}

function requireAll(source, markers, description) {
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${description}: missing ${marker}`);
  }
}

function forbidAll(source, markers, description) {
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${description}: forbidden ${marker}`);
  }
}

const transportCargo = read("crates/modules/rustok-product/ports/Cargo.toml");
const transportLib = read("crates/modules/rustok-product/ports/src/grpc/mod.rs");
const connection = read("crates/modules/rustok-product/ports/src/grpc/connection.rs");
const readme = read("crates/modules/rustok-product/ports/README.md");
const serverCargo = read("apps/server/Cargo.toml");
const services = read("apps/server/src/services/mod.rs");
const deployment = read("apps/server/src/services/product_catalog_deployment.rs");
const bootstrap = read("apps/server/src/services/server_bootstrap.rs");
const appRuntime = read("apps/server/src/services/app_runtime.rs");
const composition = read("apps/server/src/services/commerce_provider_runtime.rs");
const registrySource = read("crates/modules/rustok-product/contracts/product-fba-registry.json");
const plan = read("crates/modules/rustok-product/docs/implementation-plan.md");

requireAll(transportCargo, [
  "thiserror.workspace = true",
  "url.workspace = true",
  'features = ["tls-ring", "tls-webpki-roots"]',
  "sha2 = { workspace = true",
  'subtle = { version = "2"',
], "Product transport connection dependencies");
requireAll(transportLib, [
  "pub mod auth;",
  "pub mod connection;",
  "GrpcProductCatalogReadConnectionConfig",
  "GrpcProductCatalogReadConnectionError",
  "ValidatedGrpcProductCatalogReadConnection",
  "ProductCatalogGrpcBearerToken",
], "Product transport connection exports");
requireAll(connection, [
  "pub struct GrpcProductCatalogReadConnectionConfig",
  "pub fn validated(",
  "pub async fn connect(",
  "Url::parse(value.trim())",
  "!parsed.username().is_empty()",
  "parsed.password().is_some()",
  "parsed.query().is_some()",
  "parsed.fragment().is_some()",
  '!matches!(parsed.path(), "" | "/")',
  '"https" => true',
  '"http" if allow_insecure_loopback && is_loopback_host(parsed.host()) => false',
  "InsecureEndpointForbidden",
  "MAX_CONNECT_TIMEOUT_MS",
  "timeout_ms == 0 || timeout_ms > MAX_CONNECT_TIMEOUT_MS",
  "ClientTlsConfig::new().with_webpki_roots()",
  "tls.domain_name(domain)",
  ".connect_timeout(validated.connect_timeout)",
  ".tcp_keepalive(Some(Duration::from_secs(30)))",
], "validated Product gRPC connection");
forbidAll(connection, ["std::env::var", "CatalogService", "sea_orm"], "Product transport deployment ownership");

requireAll(serverCargo, [
  'mod-product   = ["dep:rustok-product", "dep:rustok-product-ports"',
  'rustok-product-ports = { workspace = true, optional = true',
], "server Product transport dependency");
requireAll(services, ["pub mod product_catalog_deployment;"], "server service exports");
requireAll(deployment, [
  'const PROVIDER_ENV: &str = "RUSTOK_PRODUCT_CATALOG_PROVIDER";',
  'const GRPC_ENDPOINT_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT";',
  'const GRPC_BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN";',
  'const TLS_DOMAIN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_TLS_DOMAIN";',
  '"RUSTOK_PRODUCT_CATALOG_GRPC_CONNECT_TIMEOUT_MS"',
  '"RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK"',
  "uses_grpc(deployment, DEPLOYMENT_ENV)?.unwrap_or(false)",
  'mode.eq_ignore_ascii_case("grpc")',
  "ProductCatalogGrpcBearerToken::new(remote.bearer_token.expose())",
  "GrpcProductCatalogReadConnectionConfig::new(remote.endpoint)",
  ".with_tls_domain(remote.tls_domain)",
  ".with_connect_timeout(Duration::from_millis(remote.connect_timeout_ms))",
  ".allow_insecure_loopback(remote.allow_insecure_loopback)",
  ".connect()",
  ".with_authentication(authentication)",
  "let provider = Arc::new(provider);",
  "ProductCatalogReadRuntime::external(provider.clone())",
  ".with_variant_identity_read_port(provider.clone())",
  "ctx.shared_insert(runtime);",
  "remote Product catalog authentication configuration failed",
  "remote Product catalog provider initialization failed",
  "remote Product catalog variables require a grpc provider",
  "is required for the selected grpc provider",
  "must be either embedded or grpc",
  "grpc_requires_a_bearer_token",
  "bearer_token_is_not_silently_ignored_in_embedded_mode",
  "bearer_secret_debug_is_redacted",
], "server Product catalog deployment");
forbidAll(deployment, [
  "ProductCatalogReadRuntime::in_process",
  "CatalogService::new",
  "unwrap_or_else(|_|",
  "bearer_token = %",
  "bearer_token = ?",
], "server Product catalog fail-closed deployment");

requireAll(bootstrap, [
  "bootstrap_app_runtime_inner(runtime_ctx.clone(), auth_config.clone()).await?;",
], "server router must use the shared app runtime bootstrap");
requireAll(appRuntime, [
  "bootstrap_app_runtime_inner(runtime_ctx, auth_config).await?;",
], "standalone app must use the shared app runtime bootstrap");
const sharedBootstrap = appRuntime.slice(
  appRuntime.indexOf("pub(super) async fn bootstrap_app_runtime_inner("),
);
const configureIndex = sharedBootstrap.search(
  /let Some\(product_catalog_result\)\s*=\s*await_worker_startup_or_stop\(\s*&stop,\s*configure_product_catalog_deployment\(&runtime_ctx\)\s*,?\s*\)\s*\.await/,
);
const admissionIndex = sharedBootstrap.indexOf("product_catalog_result?;");
const prepareIndex = sharedBootstrap.indexOf("prepare_module_runtime_extensions(&registry)");
const composeIndex = sharedBootstrap.indexOf("materialize_prepared_runtime_extensions_with_host_providers(");
if (!(prepareIndex >= 0 && prepareIndex < configureIndex && configureIndex < admissionIndex && admissionIndex < composeIndex)) {
  failures.push("server bootstrap must prepare owner declarations, then configure Product deployment before app runtime composition");
}

requireAll(composition, [
  ".shared_get::<rustok_product::ProductCatalogReadRuntime>()",
  ".or_else(|| server.shared_get::<rustok_product::ProductCatalogReadRuntime>())",
  "host.with_shared_value(runtime)",
  "ProductCatalogReadProfile::External",
], "host-selected Product runtime composition");
const connector = read("crates/modules/rustok-distribution/src/ai_product.rs");
requireAll(connector, [
  "shared_get::<ProductCatalogReadRuntime>()",
  "ProductCatalogReadProfile::External",
  "read.read_port()",
], "AI Product binding uses the host-selected profile");
if (composition.includes("SharedAiProductCatalogReadPort")) {
  failures.push("server must not bind Product directly to AI");
}

requireAll(readme, [
  "RUSTOK_PRODUCT_DEPLOYMENT=embedded",
  "RUSTOK_PRODUCT_CATALOG_PROVIDER=grpc",
  "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT",
  "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN",
  "RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK=true",
  "Invalid configuration or connection failure stops startup",
], "Product transport deployment documentation");

let registry;
try {
  registry = JSON.parse(registrySource);
} catch (error) {
  failures.push(`Product FBA registry is invalid JSON: ${error.message}`);
}
if (registry) {
  if (registry.status !== "boundary_ready") {
    failures.push("Product FBA registry must remain boundary_ready before runtime execution evidence");
  }
  const external = registry.external_transport ?? {};
  if (external.connection_config !== "GrpcProductCatalogReadConnectionConfig") {
    failures.push("Product registry must identify the validated connection config");
  }
  if (external.client_authentication !== "ProductCatalogGrpcBearerToken") {
    failures.push("Product registry must identify authenticated client metadata");
  }
  if (external.host_deployment !== "apps/server/src/services/product_catalog_deployment.rs") {
    failures.push("Product registry must identify the server deployment source");
  }
  if (external.runtime_factory !== "ProductCatalogReadRuntime::external") {
    failures.push("Product registry must identify the external runtime factory");
  }
  if (
    external.variant_identity_port !== "ProductVariantIdentityReadPort" ||
    !["read_variant_identities", "list_product_variant_identities"].every(
      (operation) => external.variant_identity_operations?.includes(operation),
    )
  ) {
    failures.push("Product registry must identify both remote SKU identity operations");
  }
  if (external.provider_selector_env !== "RUSTOK_PRODUCT_CATALOG_PROVIDER") {
    failures.push("Product registry must identify the provider selector environment variable");
  }
  if (external.endpoint_env !== "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT") {
    failures.push("Product registry must identify the endpoint environment variable");
  }
  if (external.bearer_token_env !== "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN") {
    failures.push("Product registry must identify the bearer token environment variable");
  }
  if (external.authentication_status !== "source_complete_execution_pending") {
    failures.push("Product registry must retain authentication execution-pending status");
  }
  if (external.status !== "runtime_wired_execution_pending") {
    failures.push("Product registry must retain runtime_wired_execution_pending status");
  }
  if (
    registry.evidence?.grpc_deployment_verifier !==
    "scripts/verify/verify-product-catalog-grpc-deployment.mjs"
  ) {
    failures.push("Product registry must link the gRPC deployment verifier");
  }
}

requireAll(plan, [
  "The production host now owns explicit Product catalog deployment selection",
  "Invalid remote configuration or connection failure aborts startup",
  "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN",
  "Adapter and production-wiring source are complete",
  "Product remains `boundary_ready` rather than",
  "remote-profile execution evidence remain open",
  "Wire a fail-closed production external Product runtime profile",
  "verify-product-catalog-grpc-deployment.mjs",
], "Product implementation plan");

if (failures.length > 0) {
  console.error("Product catalog gRPC deployment verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Product catalog gRPC deployment source verification passed");
