#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

// The allowlist names the actions this workflow may use; the pin (a 40-character commit SHA) is a
// separate rule, enforced below and globally by `verify:workflow-action-pins`. Storing one exact
// commit per action duplicated that policy and went stale on every bump of the workflow.
const ACTIONS = Object.freeze({
  checkout: "actions/checkout",
  setupNode: "actions/setup-node",
  uploadArtifact: "actions/upload-artifact",
});
const PINNED_ACTION = /^(actions\/[A-Za-z0-9_.-]+)@[0-9a-f]{40}$/;

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const failures = [];

function read(relativePath) {
  const file = path.join(repoRoot, relativePath);
  if (!fs.existsSync(file)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  const stats = fs.lstatSync(file);
  if (!stats.isFile() || stats.isSymbolicLink()) {
    failures.push(`${relativePath}: must be a regular non-symlink file`);
    return "";
  }
  return fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n");
}

function requireMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${relativePath}: missing marker ${marker}`);
  }
  return source;
}

function forbidMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${relativePath}: forbidden marker ${marker}`);
  }
}

function actionReferences(relativePath) {
  return [...read(relativePath).matchAll(/^\s*(?:-\s*)?uses:\s*([^\s#]+)(?:\s+#.*)?\s*$/gm)].map(
    (match) => match[1],
  );
}

function requireActionCounts(relativePath, expectedCounts) {
  const references = actionReferences(relativePath);
  const approved = new Set(Object.values(ACTIONS));
  for (const reference of references) {
    const pinned = PINNED_ACTION.exec(reference);
    if (!pinned) {
      failures.push(`${relativePath}: action must be pinned to a full commit SHA: ${reference}`);
      continue;
    }
    if (!approved.has(pinned[1])) {
      failures.push(`${relativePath}: unapproved action ${pinned[1]}`);
    }
  }
  for (const [action, expected] of expectedCounts) {
    const actual = references.filter((candidate) => candidate.startsWith(`${action}@`)).length;
    if (actual !== expected) {
      failures.push(`${relativePath}: expected ${expected} use(s) of ${action}, found ${actual}`);
    }
  }
}

const workflow = ".github/workflows/rust-host-browser-smoke.yml";
requireMarkers(workflow, [
  "name: Rust-hosted Browser Smoke",
  "permissions:\n  contents: read",
  "runs-on: ubuntu-24.04",
  "image: postgres:16-bookworm@sha256:05bb94c3949035f4da16815d91b389443f3dbc5db95d65e2cb9b1abbf8565974",
  "Create bounded PostgreSQL smoke role",
  "CREATEDB",
  "NOSUPERUSER",
  "NOCREATEROLE",
  "NOREPLICATION",
  "NOBYPASSRLS",
  "CONNECTION LIMIT 12",
  "Resolve exact host and migration composition",
  "cargo tree --color never --locked -p rustok-server --no-default-features",
  "--edges normal --prefix none --format '{p}|{f}'",
  "RUSTOK_BROWSER_MIGRATION_FEATURES",
  'createdb --host localhost --port 5432 --username "$RUSTOK_BROWSER_DATABASE_ROLE" "$RUSTOK_BROWSER_DATABASE"',
  '--features "$RUSTOK_BROWSER_MIGRATION_FEATURES" --bin rustok-migrate -- up',
  '--features "$RUSTOK_BROWSER_MIGRATION_FEATURES" --bin rustok-migrate -- status',
  "scripts/build/build-embedded-admin.sh",
  "--public-url /admin/",
  "npm ci --prefix apps/next-admin --no-audit --no-fund",
  "npx --no-install playwright install --with-deps chromium",
  "RUSTOK_ENV: browser-smoke",
  "SUPERADMIN_TENANT_SLUG: default",
  "scripts/build/release-composition-input.sh",
  "release_composition_features server",
  "RUSTOK_MODULES_MANIFEST: ${{ github.workspace }}/modules.toml",
  "cargo build --locked -p rustok-server --bin rustok-server",
  '--no-default-features --features "$RUSTOK_BROWSER_SERVER_FEATURES"',
  '"$CARGO_TARGET_DIR/debug/rustok-server" > rust-host-browser.log',
  "wait_for_host() {",
  "for attempt in $(seq 1 300); do",
  'curl --fail --silent --max-time 2 "http://127.0.0.1:${port}/health"',
  'wait_for_host 5150 "$(cat rust-host-browser.pid)" rust-host-browser.log',
  'wait_for_host 5151 "$(cat rust-host-browser-replica.pid)" rust-host-browser-replica.log',
  "playwright.rust-hosts.config.ts",
  "Upload Rust-host browser evidence",
  "if: always()",
  "DROP DATABASE IF EXISTS ${RUSTOK_BROWSER_DATABASE} WITH (FORCE)",
  "DROP ROLE IF EXISTS ${RUSTOK_BROWSER_DATABASE_ROLE}",
]);
forbidMarkers(workflow, [
  "permissions:\n  contents: write",
  "packages: write",
  "id-token: write",
  "secrets:",
  "continue-on-error:",
  "postgres_zero_migration_smoke_applies_from_empty_database",
  "runs-on: ubuntu-latest",
  "image: postgres:16\n",
  "postgres://postgres:postgres@",
  "RUSTOK_MIGRATION_SMOKE_ADMIN_URL: postgres://postgres",
  "cargo run -p rustok-server",
  "cargo run --locked -p rustok-server",
  "npx playwright test",
  "npm install",
  "actions/checkout@v",
  "actions/setup-node@v",
  "actions/upload-artifact@v",
]);
requireActionCounts(
  workflow,
  new Map([
    [ACTIONS.checkout, 1],
    [ACTIONS.setupNode, 1],
    [ACTIONS.uploadArtifact, 1],
  ]),
);

const nextWorkflow = ".github/workflows/browser-e2e.yml";
requireMarkers(nextWorkflow, [
  "name: Browser E2E",
  "permissions:\n  contents: read",
  "runs-on: ubuntu-24.04",
  "apps/next-admin",
  "apps/next-frontend",
  "fail-fast: false",
  "persist-credentials: false",
  "npm ci --no-audit --no-fund",
  "npx --no-install playwright install --with-deps chromium",
  "npm run test:e2e",
  "Upload Playwright diagnostics",
  "if: failure()",
]);
forbidMarkers(nextWorkflow, [
  "permissions:\n  contents: write",
  "continue-on-error:",
  "runs-on: ubuntu-latest",
  "npm install",
  "npx playwright install",
  "actions/checkout@v",
  "actions/setup-node@v",
  "actions/upload-artifact@v",
]);
requireActionCounts(
  nextWorkflow,
  new Map([
    [ACTIONS.checkout, 1],
    [ACTIONS.setupNode, 1],
    [ACTIONS.uploadArtifact, 1],
  ]),
);

requireMarkers("apps/server/config/browser-smoke.yaml", [
  "profile: multi_tenant",
  "header_name: x-tenant-slug",
  "fallback_mode: disabled",
  "enabled: false\n      driver: memory",
  "search_indexing: false",
  "rate_limit:\n      enabled: false\n      backend: memory",
  "delivery_profile: outbox",
  "email:\n      enabled: false\n      provider: none",
  "workflow_cron_enabled: false",
  "seo_bulk_enabled: false",
]);
forbidMarkers("apps/server/config/browser-smoke.yaml", [
  "meilisearch",
  "redis://",
  "transport: iggy",
  "backend: redis",
  "fallback_mode: default_tenant",
  "X-Tenant-ID",
]);

requireMarkers("apps/next-admin/playwright.rust-hosts.config.ts", [
  "testDir: './tests/rust-hosts'",
  "baseURL: process.env.RUSTOK_BROWSER_BASE_URL || 'http://127.0.0.1:5150'",
  "'x-tenant-slug': process.env.RUSTOK_BROWSER_TENANT_SLUG || 'default'",
  "name: 'rust-hosted-chromium'",
  "trace: 'retain-on-failure'",
  "video: 'retain-on-failure'",
]);

requireMarkers("apps/next-admin/tests/rust-hosts/embedded-hosts.spec.ts", [
  "health endpoint reports the running monolith",
  "server-hosted storefront renders under strict CSP",
  "embedded admin assets hydrate from the admin mount under strict CSP",
  "style-src-attr 'none'",
  "script-src-attr 'none'",
  "'unsafe-eval'",
  "style-src-attr 'unsafe-inline'",
  "<title>RusToK Storefront</title>",
  "<title>RusToK Admin</title>",
  "expectNonceBackedElements(html, 'script', 1)",
  "expectNonceBackedElements(html, 'style', 0)",
  "requestfailed",
  "pageerror",
]);

requireMarkers("scripts/build/build-embedded-admin.sh", [
  "--public-url",
  'TRUNK_BUILD_PUBLIC_URL="$public_url"',
  'cargo install trunk --version "=0.21.14" --locked',
]);
requireMarkers("apps/server/src/services/app_router.rs", [
  "dispatch_embedded_admin_fallback(admin_router, request)",
  "router.merge(storefront_router.layer(",
  "nonce_trusted_admin_elements",
]);

requireMarkers(".github/workflows/hardening-gates.yml", [
  "Verify Rust-host browser smoke structure",
  "verify-rust-host-browser-contract.mjs",
]);
requireMarkers("scripts/verify/verify-all.sh", [
  "rust-host-browser-contract  Verify embedded Rust UI browser smoke structure",
  "verify-rust-host-browser-contract.mjs:Rust-host Browser Smoke Structure",
]);

if (failures.length > 0) {
  console.error("Rust-host browser smoke contract verification failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ commit-pinned Next and migration-prepared Rust-host browser evidence are structurally bound with digest-pinned PostgreSQL, bounded role and strict CSP assertions",
);
