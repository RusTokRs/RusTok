#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const scriptPath = path.resolve(
  "scripts/verify/verify-product-catalog-grpc-deployment.mjs",
);

function write(root, relativePath, content) {
  const filePath = path.join(root, relativePath);
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, content);
}

function fixture(options = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-product-grpc-deployment-"));

  write(
    root,
    "crates/modules/rustok-product/ports/Cargo.toml",
    `thiserror.workspace = true\nurl.workspace = true\nsha2 = { workspace = true, optional = true }\nsubtle = { version = "2", optional = true }\ntonic = { workspace = true, features = ["tls-ring", "tls-webpki-roots"] }`,
  );
  write(
    root,
    "crates/modules/rustok-product/ports/src/grpc/mod.rs",
    `pub mod auth; pub mod connection; GrpcProductCatalogReadConnectionConfig GrpcProductCatalogReadConnectionError ValidatedGrpcProductCatalogReadConnection ProductCatalogGrpcBearerToken`,
  );
  const connection = options.missingTls
    ? `pub struct GrpcProductCatalogReadConnectionConfig; pub fn validated( Url::parse(value.trim()) !parsed.username().is_empty() parsed.password().is_some() parsed.query().is_some() parsed.fragment().is_some() !matches!(parsed.path(), "" | "/") "http" if allow_insecure_loopback && is_loopback_host(parsed.host()) => false InsecureEndpointForbidden MAX_CONNECT_TIMEOUT_MS timeout_ms == 0 || timeout_ms > MAX_CONNECT_TIMEOUT_MS .connect_timeout(validated.connect_timeout) .tcp_keepalive(Some(Duration::from_secs(30))) pub async fn connect(`
    : `pub struct GrpcProductCatalogReadConnectionConfig; pub fn validated( Url::parse(value.trim()) !parsed.username().is_empty() parsed.password().is_some() parsed.query().is_some() parsed.fragment().is_some() !matches!(parsed.path(), "" | "/") "https" => true "http" if allow_insecure_loopback && is_loopback_host(parsed.host()) => false InsecureEndpointForbidden MAX_CONNECT_TIMEOUT_MS timeout_ms == 0 || timeout_ms > MAX_CONNECT_TIMEOUT_MS ClientTlsConfig::new().with_webpki_roots() tls.domain_name(domain) .connect_timeout(validated.connect_timeout) .tcp_keepalive(Some(Duration::from_secs(30))) pub async fn connect(`;
  write(root, "crates/modules/rustok-product/ports/src/grpc/connection.rs", connection);
  write(
    root,
    "crates/modules/rustok-product/ports/README.md",
    `RUSTOK_PRODUCT_DEPLOYMENT=embedded RUSTOK_PRODUCT_CATALOG_PROVIDER=grpc RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK=true Invalid configuration or connection failure stops startup`,
  );

  write(
    root,
    "apps/server/Cargo.toml",
    `mod-product   = ["dep:rustok-product", "dep:rustok-product-ports"\nrustok-product-ports = { workspace = true, optional = true, features = ["grpc-client", "grpc-server"] }`,
  );
  write(
    root,
    "apps/server/src/services/mod.rs",
    `pub mod product_catalog_deployment;`,
  );
  const fallback = options.silentFallback
    ? `ProductCatalogReadRuntime::in_process unwrap_or_else(|_|`
    : "";
  const authentication = options.missingAuthentication
    ? ""
    : `const GRPC_BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN"; ProductCatalogGrpcBearerToken::new(remote.bearer_token.expose()) .with_authentication(authentication) remote Product catalog authentication configuration failed grpc_requires_a_bearer_token bearer_token_is_not_silently_ignored_in_embedded_mode bearer_secret_debug_is_redacted`;
  write(
    root,
    "apps/server/src/services/product_catalog_deployment.rs",
    `const PROVIDER_ENV: &str = "RUSTOK_PRODUCT_CATALOG_PROVIDER"; const GRPC_ENDPOINT_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT"; ${authentication} const TLS_DOMAIN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_TLS_DOMAIN"; "RUSTOK_PRODUCT_CATALOG_GRPC_CONNECT_TIMEOUT_MS" "RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK" uses_grpc(deployment, DEPLOYMENT_ENV)?.unwrap_or(false) mode.eq_ignore_ascii_case("grpc") GrpcProductCatalogReadConnectionConfig::new(remote.endpoint) .with_tls_domain(remote.tls_domain) .with_connect_timeout(Duration::from_millis(remote.connect_timeout_ms)) .allow_insecure_loopback(remote.allow_insecure_loopback) .connect() let provider = Arc::new(provider); ProductCatalogReadRuntime::external(provider.clone()) ${options.missingIdentity ? "" : ".with_variant_identity_read_port(provider.clone())"} ctx.shared_insert(runtime); remote Product catalog provider initialization failed remote Product catalog variables require a grpc provider is required for the selected grpc provider must be either embedded or grpc ${fallback}`,
  );
  write(
    root,
    "apps/server/src/services/server_bootstrap.rs",
    "let runtime = bootstrap_app_runtime_inner(runtime_ctx.clone(), auth_config.clone()).await?;",
  );
  const configure = `
    let Some(product_catalog_result) =
      await_worker_startup_or_stop(&stop, configure_product_catalog_deployment(&runtime_ctx)).await
    else { return Err(stopping); };
    ${options.ignoreConfigurationError ? "drop(product_catalog_result);" : "product_catalog_result?;"}
  `;
  const prepare = "let prepared_runtime_extensions = prepare_module_runtime_extensions(&registry)?;";
  const compose = "let providers = materialize_prepared_runtime_extensions_with_host_providers(prepared_runtime_extensions);";
  write(
    root,
    "apps/server/src/services/app_runtime.rs",
    `pub async fn bootstrap_app_runtime() {
      let runtime = bootstrap_app_runtime_inner(runtime_ctx, auth_config).await?;
    }
    pub(super) async fn bootstrap_app_runtime_inner() {
      ${options.lateDeclarations ? "" : prepare}
      ${options.bootstrapAfter ? `${compose} ${configure}` : `${configure} ${options.lateDeclarations ? prepare : ""} ${compose}`}
    }`,
  );
  write(
    root,
    "apps/server/src/services/commerce_provider_runtime.rs",
    `.shared_get::<rustok_product::ProductCatalogReadRuntime>() .or_else(|| server.shared_get::<rustok_product::ProductCatalogReadRuntime>()) host.with_shared_value(runtime) ProductCatalogReadProfile::External`,
  );

  write(root, "crates/modules/rustok-distribution/src/ai_product.rs", "shared_get::<ProductCatalogReadRuntime>() ProductCatalogReadProfile::External read.read_port()");

  const falsePromotion = options.falsePromotion === true;
  const staleRegistry = options.staleRegistry === true;
  write(
    root,
    "crates/modules/rustok-product/contracts/product-fba-registry.json",
    JSON.stringify({
      status: falsePromotion ? "transport_verified" : "boundary_ready",
      evidence: {
        grpc_deployment_verifier:
          "scripts/verify/verify-product-catalog-grpc-deployment.mjs",
      },
      external_transport: {
        connection_config: "GrpcProductCatalogReadConnectionConfig",
        client_authentication: "ProductCatalogGrpcBearerToken",
        host_deployment: "apps/server/src/services/product_catalog_deployment.rs",
        runtime_factory: "ProductCatalogReadRuntime::external",
        variant_identity_port: "ProductVariantIdentityReadPort",
        variant_identity_operations: ["read_variant_identities", "list_product_variant_identities"],
        provider_selector_env: "RUSTOK_PRODUCT_CATALOG_PROVIDER",
        endpoint_env: "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT",
        bearer_token_env: "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN",
        authentication_status: "source_complete_execution_pending",
        status: staleRegistry
          ? "source_complete_execution_pending"
          : falsePromotion
            ? "transport_verified"
            : "runtime_wired_execution_pending",
      },
    }),
  );
  write(
    root,
    "crates/modules/rustok-product/docs/implementation-plan.md",
    options.missingPlan
      ? "Product plan"
      : "The production host now owns explicit Product catalog deployment selection. Invalid remote configuration or connection failure aborts startup. RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN. Adapter and production-wiring source are complete. Product remains `boundary_ready` rather than `transport_verified`; configured remote-profile execution evidence remain open. Wire a fail-closed production external Product runtime profile. verify-product-catalog-grpc-deployment.mjs",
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
    assert.notEqual(result.status, 0, "expected Product deployment mutation to fail");
    assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("Product catalog gRPC deployment guard accepts canonical fixture", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("deployment guard rejects missing TLS policy", () => {
  reject({ missingTls: true }, /validated Product gRPC connection/);
});

test("deployment guard rejects a remote runtime without SKU identity", () => {
  reject({ missingIdentity: true }, /with_variant_identity_read_port/);
});

test("deployment guard rejects missing authentication", () => {
  reject({ missingAuthentication: true }, /server Product catalog deployment/);
});

test("deployment guard rejects silent embedded fallback", () => {
  reject({ silentFallback: true }, /fail-closed deployment/);
});

test("deployment guard rejects configuration after app bootstrap", () => {
  reject({ bootstrapAfter: true }, /before app runtime composition/);
});
test("deployment guard rejects owner declaration preparation after provider connection", () => {
  reject({ lateDeclarations: true }, /prepare owner declarations/);
});

test("deployment guard rejects continuing after Product configuration fails", () => {
  reject({ ignoreConfigurationError: true }, /before app runtime composition/);
});

test("deployment guard rejects stale registry status", () => {
  reject({ staleRegistry: true }, /runtime_wired_execution_pending/);
});

test("deployment guard rejects false transport promotion", () => {
  reject({ falsePromotion: true }, /remain boundary_ready|runtime_wired_execution_pending/);
});

test("deployment guard rejects missing plan handoff", () => {
  reject({ missingPlan: true }, /Product implementation plan/);
});
