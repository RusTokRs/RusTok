#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve(
  "scripts/verify/verify-product-catalog-grpc-service-host.mjs",
);

function write(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-product-service-host-"));
  write(root, "Cargo.toml", `members = ["crates/modules/*"]`);
  write(
    root,
    "crates/modules/rustok-product/Cargo.toml",
    `name = "rustok-product"
name = "rustok-product-catalog-service"
path = "src/bin/service.rs"
required-features = ["service"]
rustok-api = { workspace = true, optional = true }
rustok-outbox-storage = { workspace = true, optional = true }
rustok-product-ports = { workspace = true, optional = true }
service = ["rustok-product-ports/grpc-server"]
rustok-telemetry = { workspace = true, optional = true }
sea-orm = { workspace = true, optional = true }
tonic = { workspace = true, optional = true, features = ["tls-ring"] }`,
  );

  const ownerComposition = options.missingOwnerComposition
    ? ""
    : `CatalogService::new(database, event_bus) database_publisher(&database).await? TransactionalEventBus::read_only() ProductCatalogGrpcService::new(provider.clone()) .with_variant_identity_read_port(provider.clone()) .with_attached_values_read_port(provider) .with_allowed_operations([ProductCatalogGrpcOperation::ReadAttachedValues])`;
  const authentication = options.missingAuthentication
    ? ""
    : `ProductCatalogGrpcBearerInterceptor::from_bearer_token( PortActor::service(config.trusted_service_actor.clone()) ProductCatalogReadServiceServer::with_interceptor(service, interceptor) required_secret_env(BEARER_TOKEN_ENV) validate_service_actor(required_env(`;
  const security = options.insecurePublicPlaintext
    ? ""
    : `TLS_CERT_PATH_ENV} and {TLS_KEY_PATH_ENV} must be configured together bind.ip().is_loopback() Product catalog service TLS is required unless explicit loopback plaintext is enabled`;
  const schemaPreflight = options.missingSchemaPreflight
    ? ""
    : `entities::{Product, ProductVariant} EntityTrait
REQUIRED_SCHEMA_TABLES: [&str; 4] = ["products", "product_variants", "product_attached_localized_values", "product_index_refresh_causes"]
async fn verify_required_schema(database: &DatabaseConnection)
Product::find() ProductVariant::find()
schema_preflight_error("products") schema_preflight_error("product_variants") schema_preflight_error("product_attached_localized_values")
run platform migrations before starting the service Product catalog database schema preflight passed`;
  const listenerOrder = options.prematureListenerMarker
    ? "Product catalog gRPC service listening\nTcpListener::bind(config.bind)"
    : "TcpListener::bind(config.bind)\nProduct catalog gRPC service listening";
  const commandSchemaPreflight = options.missingCommandSchemaPreflight
    ? ""
    : `let commands_enabled = config.command_authentication.is_some();
if commands_enabled {
idempotency::verify_readable_schema(&database)
schema_preflight_error("owner_operation_receipts")
}`;
  const startupOrder = options.misorderedSchemaPreflight
    ? `verify_required_schema(&database).await?;
let database = connect_database(&config).await?;
${commandSchemaPreflight}
let (delivery, events) = database_publisher(&database).await?;
Product catalog database schema preflight passed
let mut server = Server::builder();
${listenerOrder}`
    : `let database = connect_database(&config).await?;
verify_required_schema(&database).await?;
${commandSchemaPreflight}
let (delivery, events) = database_publisher(&database).await?;
Product catalog database schema preflight passed
let mut server = Server::builder();
${listenerOrder}`;
  const secretLeak = options.leakedSecret ? "bearer_token = %token" : "";
  write(
    root,
    "crates/modules/rustok-product/src/bin/service.rs",
    `
${ownerComposition}
${authentication}
${security}
${schemaPreflight}
${startupOrder}
${secretLeak}
config.command_authentication.map ProductCatalogGrpcBearerInterceptor::new(authentication) .add_optional_service(command_service) .with_allowed_operations(ProductCatalogGrpcOperation::COMMAND) .with_attached_values_write_port(command_provider) ProductCatalogGrpcOperation::UpdateAttachedValues ProductCatalogGrpcOperation::DeleteAttachedValues
ServerTlsConfig::new().identity(identity) ${options.missingTcpNoDelay
  ? ".serve_with_incoming_shutdown(TcpIncoming::from(listener), shutdown_signal())"
  : ".serve_with_incoming_shutdown(TcpIncoming::from(listener).with_nodelay(Some(true)), shutdown_signal())"}
DATABASE_URL_ENV: &str = "RUSTOK_PRODUCT_CATALOG_DATABASE_URL"
BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN"
TRUSTED_SERVICE_ACTOR_ENV: &str = "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR"
TLS_CERT_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH"
TLS_KEY_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_KEY_PATH"
"RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK"
matches!(parsed.scheme(), "postgres" | "postgresql")
struct RedactedSecret(String) formatter.write_str("[REDACTED]") database_target = %config.database_target options.sqlx_logging(false)
map_err(|_| anyhow!("Product catalog PostgreSQL connection failed"))
service_name: "rustok-product-catalog-service".to_string() rustok_telemetry::init(telemetry_config)? rustok_telemetry::otel::shutdown().await
tokio::signal::ctrl_c() SignalKind::terminate() Product catalog gRPC service shutdown requested
secrets_are_redacted_from_debug_output database_must_be_postgresql_and_debug_target_excludes_credentials required_schema_tables_belong_to_product plaintext_requires_explicit_loopback_bind tls_requires_certificate_and_key_as_a_pair trusted_service_actor_is_server_configured_and_bounded
`,
  );
  write(
    root,
    "crates/modules/rustok-product/README.md",
    `## Standalone service configuration \`ProductCatalogCommandPort\` CatalogService ProductCatalogGrpcService ProductCatalogGrpcBearerInterceptor Events publisher command service is registered only when both command variables are set does not run migrations at startup ### Schema preflight products product_variants sys_events before tonic starts listening does not silently continue with partial readiness RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK=true RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR cargo run -p rustok-product --bin rustok-product-catalog-service --features service does not claim this command was executed boundary_ready`,
  );

  write(
    root,
    "crates/modules/rustok-product/contracts/product-fba-registry.json",
    JSON.stringify({
      status: options.falsePromotion ? "transport_verified" : "boundary_ready",
      evidence: {
        grpc_service_host_verifier:
          "scripts/verify/verify-product-catalog-grpc-service-host.mjs",
      },
      external_transport: {
        provider_host_crate: "rustok-product",
        provider_host_source:
          "crates/modules/rustok-product/src/bin/service.rs",
        provider_host_binary: "rustok-product-catalog-service",
        provider_host_database: "postgresql",
        provider_host_event_transport: "Events database publisher",
        provider_host_transport_security: "tls_or_explicit_loopback",
        provider_host_authenticator: "ProductCatalogGrpcBearerInterceptor",
        provider_host_trusted_actor_env:
          "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR",
        provider_host_schema_preflight_tables: [
          "products",
          "product_variants",
          "product_attached_localized_values",
          "product_index_refresh_causes",
        ],
        provider_host_schema_preflight_order:
          "after_connect_before_owner_and_listener",
        provider_host_command_schema_preflight_tables: ["owner_operation_receipts"],
        provider_host_schema_preflight_status: options.falseSchemaExecution
          ? "runtime_verified"
          : "source_complete_execution_pending",
        provider_host_status: options.falseExecution
          ? "runtime_verified"
          : "source_complete_execution_pending",
      },
    }),
  );
  write(
    root,
    "crates/modules/rustok-product/docs/implementation-plan.md",
    options.missingPlan
      ? "Product plan"
      : "standalone Product catalog service host is source-complete rustok-product-catalog-service Events publisher TLS-by-default schema preflight is source-complete products product_variants sys_events Schema-preflight execution evidence remains open provider-host execution evidence remains open Product remains `boundary_ready` cargo run -p rustok-product --bin rustok-product-catalog-service --features service verify-product-catalog-grpc-service-host.mjs",
  );
  return root;
}

function run(root) {
  return spawnSync("node", [scriptPath], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function reject(options, pattern) {
  const root = fixture(options);
  try {
    const result = run(root);
    assert.notEqual(result.status, 0, "expected Product service-host mutation to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("Product catalog service-host guard accepts canonical fixture", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("guard rejects missing owner and Events composition", () => {
  reject({ missingOwnerComposition: true }, /Product owner gRPC host composition/);
});

test("guard rejects missing TLS and loopback fail-closed policy", () => {
  reject({ insecurePublicPlaintext: true }, /fail-closed configuration/);
});

test("guard rejects unauthenticated provider host", () => {
  reject({ missingAuthentication: true }, /owner gRPC host composition|secret and authority/);
});

test("guard rejects missing schema preflight", () => {
  reject({ missingSchemaPreflight: true }, /Product service schema preflight/);
});

test("guard rejects schema preflight after owner composition", () => {
  reject({ misorderedSchemaPreflight: true }, /startup preflight order/);
});

test("guard requires the receipt check before starting a command provider", () => {
  reject({ missingCommandSchemaPreflight: true }, /startup preflight order/);
});

test("guard rejects the listening marker before the bind", () => {
  reject({ prematureListenerMarker: true }, /startup preflight order/);
});

test("guard rejects a pre-bound listener without TCP_NODELAY", () => {
  reject({ missingTcpNoDelay: true }, /TCP_NODELAY/);
});

test("guard rejects credential logging", () => {
  reject({ leakedSecret: true }, /ownership and secret boundary/);
});

test("guard rejects premature schema-preflight execution claim", () => {
  reject({ falseSchemaExecution: true }, /provider_host_schema_preflight_status/);
});

test("guard rejects premature host execution claim", () => {
  reject({ falseExecution: true }, /provider_host_status/);
});

test("guard rejects premature Product promotion", () => {
  reject({ falsePromotion: true }, /remain boundary_ready/);
});

test("guard rejects missing implementation-plan handoff", () => {
  reject({ missingPlan: true }, /service-host implementation plan/);
});
