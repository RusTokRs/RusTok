#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const ACTIONS = Object.freeze({
  // Action *names*: the allowlist is the supply-chain rule, the SHA pin is a separate rule enforced
  // below and globally by `verify:workflow-action-pins`. Hard-coding one commit per action here made
  // every workflow bump a guard failure without adding any protection.
  checkout: "actions/checkout",
  setupNode: "actions/setup-node",
  uploadArtifact: "actions/upload-artifact",
  downloadArtifact: "actions/download-artifact",
  attest: "actions/attest",
});

function parseArguments(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--root") {
      const value = argv[index + 1];
      if (!value) throw new Error("--root requires a value");
      options.root = value;
      index += 1;
      continue;
    }
    throw new Error(`unknown argument: ${argv[index]}`);
  }
  return options;
}

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const options = parseArguments(process.argv.slice(2));
const repoRoot = path.resolve(options.root || path.resolve(scriptDir, "../.."));
const failures = [];

function absolute(relativePath) {
  return path.join(repoRoot, relativePath);
}

function read(relativePath) {
  const file = absolute(relativePath);
  if (!fs.existsSync(file)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  const stats = fs.lstatSync(file);
  if (!stats.isFile() || stats.isSymbolicLink()) {
    failures.push(`${relativePath}: must be a regular non-symlink file`);
    return "";
  }
  return fs.readFileSync(file, "utf8");
}

function requireMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${relativePath}: missing marker ${marker}`);
  }
}

function forbidMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${relativePath}: forbidden marker ${marker}`);
  }
}

function count(source, marker) {
  return source.split(marker).length - 1;
}

function requireCount(relativePath, marker, expected) {
  const actual = count(read(relativePath), marker);
  if (actual !== expected) {
    failures.push(`${relativePath}: expected ${expected} occurrence(s) of ${marker}, found ${actual}`);
  }
}

function actionReferences(relativePath) {
  return [...read(relativePath).matchAll(/^\s*(?:-\s+)?uses:\s*([^\s#]+)(?:\s+#.*)?\s*$/gm)].map(
    (match) => match[1],
  );
}

function requirePinnedGithubActions(relativePath, expectedCounts) {
  const references = actionReferences(relativePath);
  for (const reference of references) {
    if (!reference.startsWith("actions/")) {
      failures.push(`${relativePath}: non-GitHub action is forbidden: ${reference}`);
      continue;
    }
    if (!/^actions\/[A-Za-z0-9_.-]+@[0-9a-f]{40}$/.test(reference)) {
      failures.push(`${relativePath}: action must be pinned to a full lowercase commit SHA: ${reference}`);
    }
  }
  const allowed = new Set(Object.values(ACTIONS));
  for (const reference of references) {
    const name = reference.split("@")[0];
    if (!allowed.has(name)) failures.push(`${relativePath}: unapproved action reference ${reference}`);
  }
  for (const [action, expected] of expectedCounts) {
    const actual = references.filter((candidate) => candidate.startsWith(`${action}@`)).length;
    if (actual !== expected) {
      failures.push(`${relativePath}: expected ${expected} use(s) of ${action}, found ${actual}`);
    }
  }
}

const releaseWorkflow = ".github/workflows/release.yml";
requireMarkers(releaseWorkflow, [
  "name: Release",
  'tags:\n      - "v*.*.*"',
  "cancel-in-progress: false",
  "refs/tags/${GITHUB_REF_NAME}^{tag}",
  ".verification.verified",
  "git show-ref --verify --quiet refs/remotes/origin/main",
  "git merge-base --is-ancestor",
  "repos/${GITHUB_REPOSITORY}/immutable-releases",
  "verify-release-collisions.mjs",
  "--github-release",
  "verify-release-contract.mjs",
  "Build same-origin Pages inline edit release composition",
  "Rebuild same-origin Pages inline edit release composition",
  "scripts/build/build-pages-inline-edit-deployment.sh",
  "--trunk-tool-root \"$GITHUB_WORKSPACE/.tools/trunk-0.21.14\"",
  "--wasm-bindgen-tool-root \"$GITHUB_WORKSPACE/.tools/wasm-bindgen-cli\"",
  "--admin-target-dir \"$GITHUB_WORKSPACE/target/admin-assets\"",
  "--server-target-dir \"$CARGO_TARGET_DIR\"",
  "RUSTOK_EMBEDDED_ADMIN_RUSTFLAGS",
  "rustup toolchain install 1.100.1 --profile minimal --no-self-update",
  "cache-dependency-path: apps/admin/package-lock.json",
  "package-server.sh",
  "cargo metadata --locked --format-version 1",
  "generate-spdx-sbom.mjs",
  "Release archive is not reproducible",
  "--container-tag",
  "--platform linux/amd64",
  "--provenance=mode=max",
  "--sbom=true",
  "containerimage.digest",
  "subject-checksums: release-artifacts/SHA256SUMS",
  "sbom-path: release-artifacts/${{ needs.build.outputs.sbom_name }}",
  "finalize-release-artifacts.mjs",
  "sha256sum --check SHA256SUMS",
  "extract-release-notes.mjs",
  'test "${#assets[@]}" -eq 5',
  "release create",
  "--verify-tag",
  "packages: write",
  "id-token: write",
  "attestations: write",
  "artifact-metadata: write",
]);
requireCount(releaseWorkflow, "persist-credentials: false", 6);
requireCount(releaseWorkflow, "verify-release-collisions.mjs", 3);
requireCount(releaseWorkflow, "scripts/build/build-pages-inline-edit-deployment.sh", 2);
requireCount(releaseWorkflow, "RUSTOK_EMBEDDED_ADMIN_RUSTFLAGS", 2);
forbidMarkers(releaseWorkflow, [
  "workflow_dispatch:",
  "pull_request:",
  "pull_request_target:",
  "continue-on-error:",
  "runs-on: ubuntu-latest",
  "git fetch --no-tags origin main",
  "gh release upload",
  "gh release view",
  "docker buildx imagetools inspect",
  "--clobber",
  "--provenance=false",
  "--sbom=false",
  "cargo install trunk --version latest",
  "Build embedded admin assets",
  "Rebuild embedded admin assets",
  "cargo build --locked --release -p rustok-server --bin rustok-server",
  "actions/checkout@v",
  "actions/setup-node@v",
  "actions/upload-artifact@v",
  "actions/download-artifact@v",
  "actions/attest@v",
]);
requirePinnedGithubActions(
  releaseWorkflow,
  new Map([
    [ACTIONS.checkout, 6],
    [ACTIONS.setupNode, 6],
    [ACTIONS.uploadArtifact, 3],
    [ACTIONS.downloadArtifact, 4],
    [ACTIONS.attest, 3],
  ]),
);

const infrastructureWorkflow = ".github/workflows/release-infrastructure.yml";
requireMarkers(infrastructureWorkflow, [
  "name: Release Infrastructure",
  "pull_request_target:",
  "workflow_dispatch:",
  "allow_infrastructure_changes:",
  "permissions:\n  contents: read",
  "Require release-infra-approved for release infrastructure changes",
  "base/scripts/verify/verify-release-infrastructure-approval.mjs",
  "steps.policy.outputs.changed == 'false'",
  "base/scripts/verify/verify-release-supply-chain-contract.mjs",
  "base/scripts/verify/verify-release-runtime-image-contract.mjs",
  "base/scripts/verify/verify-release-readiness-contract.mjs",
  "steps.policy.outputs.changed == 'true'",
  "head/scripts/verify/verify-release-tooling-self-test.mjs",
  "head/scripts/verify/verify-release-runtime-image-contract.mjs",
  "head/scripts/verify/verify-release-readiness-contract.mjs",
  "--root \"$GITHUB_WORKSPACE/head\"",
  "persist-credentials: false",
]);
requireCount(infrastructureWorkflow, "persist-credentials: false", 2);
forbidMarkers(infrastructureWorkflow, [
  "permissions:\n  contents: write",
  "packages: write",
  "id-token: write",
  "attestations: write",
  "artifact-metadata: write",
  "secrets:",
  "continue-on-error:",
  "runs-on: ubuntu-latest",
  "actions/checkout@v",
  "actions/setup-node@v",
]);
requirePinnedGithubActions(
  infrastructureWorkflow,
  new Map([
    [ACTIONS.checkout, 2],
    [ACTIONS.setupNode, 1],
  ]),
);

const hardeningWorkflow = ".github/workflows/hardening-gates.yml";
requireMarkers(hardeningWorkflow, [
  "Verify release tooling fixtures",
  "verify-release-tooling-self-test.mjs",
  "Verify release infrastructure approval fixtures",
  "verify-release-infra-self-test.mjs",
  "Verify release supply-chain gate structure",
  "verify-release-supply-chain-contract.mjs",
  "Verify release runtime image pin",
  "verify-release-runtime-image-contract.mjs",
  "Verify release readiness documentation",
  "verify-release-readiness-contract.mjs",
]);
forbidMarkers(hardeningWorkflow, ["actions/checkout@v", "actions/setup-node@v"]);
requirePinnedGithubActions(
  hardeningWorkflow,
  new Map([
    [ACTIONS.checkout, 2],
    [ACTIONS.setupNode, 2],
  ]),
);

requireMarkers("scripts/release/verify-release-contract.mjs", [
  "CANONICAL_SEMVER",
  "workspace version",
  "Cargo.lock must contain exactly one ${packageName} package",
  "contains an unreplaced placeholder",
  "duplicate [${section}] section",
  "new Date(timestamp).toISOString().slice(0, 10) !== releaseDate",
  "function runSelfTest",
]);
requireMarkers("scripts/release/verify-release-collisions.mjs", [
  "status === 404",
  "unexpected HTTP ${status}",
  "AbortSignal.timeout(15_000)",
  "api.github.com/repos/${repository}/releases/tags",
  "https://ghcr.io/v2/${repositoryPath}/manifests",
  'new URL("https://ghcr.io/token")',
  'url.searchParams.set("scope", `repository:${repositoryPath}:pull`)',
  "function runSelfTest",
]);
requireMarkers("scripts/release/generate-spdx-sbom.mjs", [
  'spdxVersion: "SPDX-2.3"',
  'dataLicense: "CC0-1.0"',
  "function reachablePackageIds",
  "dependency graph is missing resolve node",
  "DEPENDS_ON",
  "rustok-admin",
  '"licenseListVersion" in parsed.creationInfo',
  "function runSelfTest",
]);
requireMarkers("scripts/release/finalize-release-artifacts.mjs", [
  "function requireExactNames",
  "--image-metadata must be <directory>/container-image.json",
  "release source asset set",
  "checksummed release asset set",
  "rustok-server-${options.version}-linux-x86_64.tar.gz",
  "rustok-server-${options.version}.spdx.json",
  "unexpected.txt",
  "function runSelfTest",
]);
requireMarkers("scripts/release/package-server.sh", [
  "set -euo pipefail",
  "--sort=name",
  '--mtime="@$epoch"',
  "--numeric-owner",
  "gzip -n -9",
  "config directory must not contain symlinks",
]);
forbidMarkers("scripts/release/package-server.sh", ["eval ", "tar -czf", "|| true"]);
requireMarkers("scripts/release/extract-release-notes.mjs", [
  "RELEASE_HEADING",
  "exactly one release heading",
  "function runSelfTest",
]);

requireMarkers("scripts/build/build-embedded-admin.sh", [
  "set -euo pipefail",
  "--public-url",
  "--pages-inline-edit-launch",
  'public_url="/admin/"',
  '[[ "$public_url" =~ ^/([A-Za-z0-9._-]+/)*$ ]]',
  'cargo install trunk --version "=0.21.14" --locked',
  'CARGO_TARGET_DIR="$tool_root/target"',
  "rustup target add wasm32-unknown-unknown",
  'npm ci --prefix "$repo_root/apps/admin" --no-audit --no-fund',
  'TRUNK_BUILD_PUBLIC_URL="$public_url"',
  'TRUNK_BUILD_LOCKED="true"',
  'env -u RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN',
  'env RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN=true',
  "--no-default-features",
  '--features "$admin_features,pages-inline-edit-launch"',
  "release_composition_features admin",
  "embedded admin output contains a root-mounted asset URL",
]);
forbidMarkers("scripts/build/build-embedded-admin.sh", ["cargo install trunk --locked", "|| true", "eval "]);
requireMarkers("scripts/build/build-embedded-admin.sh", [
  "--hydrate", "release_composition_features admin-hydrate",
  "--wasm-opt-sha256", "cargo build --release --offline --locked -p rustok-admin --lib",
  "scripts/build/pack-embedded-admin-hydration.py",
]);
requireMarkers("scripts/build/pack-embedded-admin-hydration.py", [
  "wasm-bindgen must match Cargo.lock", "wasm-opt does not match the reviewed SHA-256",
  "fingerprint = bundle_hash(output)", "hydration-bundle.txt",
  "stage.rename(dist)", "backup.rename(dist)",
]);

requireMarkers(".dockerignore", [
  "!scripts/build",
  "!scripts/build/build-embedded-admin.sh",
  "!scripts/build/pack-embedded-admin-hydration.py",
  "!scripts/build/build-pages-inline-edit-deployment.sh",
  "!scripts/build/build-pages-inline-edit-server.sh",
  "!scripts/build/build-standalone-admin-ssr.sh",
  "!scripts/build/release-composition-input.sh",
]);
requireMarkers("apps/server/Dockerfile", [
  "ARG RUSTOK_MODULES_MANIFEST\n",
  "ARG RUSTOK_MODULES_MANIFEST_SHA256",
]);
requireMarkers("scripts/build/release-composition-input.sh", [
  "RUSTOK_MODULES_MANIFEST",
  "cargo run --locked --quiet",
  "rustok-release-composition",
  "stage_release_composition_input",
  "RUSTOK_MODULES_MANIFEST_SHA256",
  'sha256sum < "$destination"',
]);

requireMarkers("scripts/build/build-pages-inline-edit-deployment.sh", [
  "set -euo pipefail",
  "build-embedded-admin.sh",
  "build-pages-inline-edit-server.sh",
  'stage_release_composition_input "$composition_dir/modules.toml"',
  "--pages-inline-edit-launch",
  "--profile release",
  "RUSTOK_EMBEDDED_ADMIN_RUSTFLAGS",
  "RUSTOK_PAGES_INLINE_EDIT_CLIENT_RUSTFLAGS",
  'RUSTFLAGS="$admin_rustflags"',
  'RUSTFLAGS="$server_rustflags"',
  "pages-inline-edit-bootstrap.js",
  "rustok_storefront.js",
  "rustok_storefront_bg.wasm",
  'test -x "$server_target_dir/release/rustok-server"',
]);
forbidMarkers("scripts/build/build-pages-inline-edit-deployment.sh", ["|| true", "eval "]);

requireMarkers("scripts/build/build-pages-inline-edit-server.sh", [
  "set -euo pipefail",
  'node "$client_builder" --print-wasm-bindgen-version',
  'cargo install wasm-bindgen-cli',
  '--version "=$wasm_bindgen_version"',
  "--locked",
  "RUSTOK_PAGES_INLINE_EDIT_CLIENT_RUSTFLAGS",
  'RUSTFLAGS="$client_rustflags"',
  'RUSTFLAGS="$server_rustflags"',
  "RUSTOK_WASM_BINDGEN_BIN",
  '--features "$server_features,pages-inline-edit-assets"',
  "release_composition_features server",
  "pages-inline-edit-bootstrap.js",
  "rustok_storefront.js",
  "rustok_storefront_bg.wasm",
]);
forbidMarkers("scripts/build/build-pages-inline-edit-server.sh", ["|| true", "eval "]);

requireMarkers("apps/storefront/scripts/build-pages-inline-edit-client.mjs", [
  'import { buildStorefrontWasmClient } from "./build-wasm-client.mjs"',
  "buildStorefrontWasmClient({",
  'feature: "pages-inline-edit-hydrate"',
  'defaultAssetDir: "target/site/assets/pages-inline-edit"',
  "[--print-wasm-bindgen-version]",
]);
requireMarkers("apps/storefront/scripts/build-wasm-client.mjs", [
  'readFileSync(path.join(repoRoot, "Cargo.lock"), "utf8")',
  'process.argv[2] === "--print-wasm-bindgen-version"',
  '"--locked"',
  "RUSTOK_WASM_BINDGEN_BIN",
  'run(wasmBindgen, ["--version"], true)',
  "renameSync(stagingRoot, targetRoot)",
  "Cargo.lock must contain exactly one ${packageName} version",
]);

requireMarkers("apps/admin/Trunk.toml", [
  'trunk-version = "=0.21.14"',
  "locked = true",
  'command = "node"',
  'command_arguments = ["scripts/tailwind-build.mjs"]',
]);
forbidMarkers("apps/admin/Trunk.toml", ["tailwind-build.cmd", "locked = false"]);
requireMarkers("apps/admin/scripts/tailwind-build.mjs", [
  "TRUNK_STAGING_DIR",
  'path.join(adminRoot, "node_modules", ".bin", "tailwindcss")',
  'spawnSync(executable, ["-i", "input.css", "-o", output, "--minify"]',
  "Tailwind hook did not create a non-empty",
]);
requireMarkers("apps/admin/index.html", ['href="output.css"', "RusToK Admin"]);
forbidMarkers("apps/admin/index.html", ['href="/output.css"']);
requireMarkers("scripts/verify/verify-release-tooling-self-test.mjs", [
  "verify-release-contract.mjs",
  "resolve-release-history.mjs",
  "verify-release-manifests.mjs",
  "verify-release-collisions.mjs",
  "generate-spdx-sbom.mjs",
  "finalize-release-artifacts.mjs",
  "extract-release-notes.mjs",
  "package-server.sh",
]);
requireMarkers("scripts/verify/verify-release-infrastructure-approval.mjs", [
  'const APPROVAL_LABEL = "release-infra-approved"',
  ".github/workflows/release.yml",
  ".github/workflows/release-infrastructure.yml",
  ".github/workflows/hardening-gates.yml",
  "scripts/release/resolve-release-history.mjs",
  "scripts/release/migration-bootstrap.json",
  "scripts/release/verify-release-manifests.mjs",
  "apps/admin/Trunk.toml",
  "apps/admin/package-lock.json",
  "apps/admin/scripts/tailwind-build.mjs",
  "scripts/build/build-embedded-admin.sh",
  "scripts/build/build-pages-inline-edit-deployment.sh",
  "scripts/build/build-pages-inline-edit-server.sh",
  "apps/storefront/scripts/build-pages-inline-edit-client.mjs",
  "apps/storefront/scripts/build-wasm-client.mjs",
  "apps/server/Dockerfile.release",
  "docs/release/RELEASE_READINESS_CHECKLIST.md",
  "scripts/verify/verify-release-runtime-image-contract.mjs",
  "scripts/verify/verify-release-readiness-contract.mjs",
  "scripts/verify/verify-all.sh",
  "verify-release-collisions.mjs",
  "function changedProtectedPaths",
  "function approvalDecision",
]);

requireMarkers("apps/server/Dockerfile.release", [
  "FROM debian:bookworm-20260713-slim@sha256:7b140f374b289a7c2befc338f42ebe6441b7ea838a042bbd5acbfca6ec875818",
  "org.opencontainers.image.base.digest",
  "snapshot.debian.org/archive/debian/20260713T000000Z",
  'Acquire::Check-Valid-Until "false";',
  "--uid 10001 --gid 10001",
  "COPY --chown=10001:10001 rustok-server",
  "mkdir --parents /app/config",
  "chown 10001:10001 /app/config",
  "USER 10001:10001",
  'ENTRYPOINT ["/app/rustok-server"]',
]);
// Config is supplied by the operator at runtime. The release image may copy
// only the packaged executable; do not admit any second build-context input.
const releaseImageCopies = read("apps/server/Dockerfile.release")
  .split(/\r?\n/)
  .map((line) => line.trim())
  .filter((line) => /^(?:ADD|COPY)(?:\s|$)/i.test(line));
if (
  releaseImageCopies.length !== 1 ||
  releaseImageCopies[0] !== "COPY --chown=10001:10001 rustok-server /app/rustok-server"
) {
  failures.push("apps/server/Dockerfile.release: copy only the release executable, never configuration");
}

forbidMarkers("apps/server/Dockerfile.release", [
  "FROM debian:bookworm-slim",
  "FROM debian:${DEBIAN_VERSION}-slim",
  "deb.debian.org",
  "security.debian.org",
  "postgresql-client",
  "curl",
  "USER root",
  "|| true",
  "cargo build",
]);
requireMarkers("apps/server/Dockerfile", [
  "FROM node:22-bookworm-slim AS node-runtime",
  "COPY --from=node-runtime /usr/local /usr/local",
  'cargo install trunk --version "=0.21.14" --locked --root /opt/trunk',
  "bash scripts/build/build-embedded-admin.sh",
  "bash scripts/build/build-pages-inline-edit-deployment.sh",
  "--skip-tool-install",
  "--skip-trunk-tool-install",
  "--wasm-bindgen-tool-root /opt/wasm-bindgen-cli",
  "--admin-target-dir /workspace/target/admin-assets",
  "--server-target-dir /workspace/target",
  "test -s /workspace/apps/admin/dist/index.html",
  "pages-inline-edit-bootstrap.js",
  "rustok_storefront.js",
  "rustok_storefront_bg.wasm",
  "test -x /workspace/target/release/rustok-server",
  "--uid 10001 --gid 10001",
  "USER 10001:10001",
]);
requireCount("apps/server/Dockerfile", "bash scripts/build/build-embedded-admin.sh", 1);
requireCount("apps/server/Dockerfile", "bash scripts/build/build-pages-inline-edit-deployment.sh", 1);
forbidMarkers("apps/server/Dockerfile", [
  "cargo build --locked --release -p rustok-server --bin rustok-server",
  "|| true",
]);
requireMarkers(".dockerignore", [".git", ".github", "**/target", "**/node_modules", ".env.*"]);
requireMarkers("scripts/verify/verify-all.sh", [
  "verify-release-tooling-self-test.mjs:Release Tooling Fixtures",
  "verify-release-infra-self-test.mjs:Release Infrastructure Approval Fixtures",
  "verify-release-supply-chain-contract.mjs:Release Supply-chain Gate Structure",
]);

if (failures.length > 0) {
  console.error(`Release supply-chain contract verification failed for ${repoRoot}:`);
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  `✔ release workflows use commit-pinned GitHub actions and preserve signed tags, exact same-origin Pages inline-edit composition, bounded admin mounts, immutable releases, reproducible assets, scoped SPDX, attestations and base-owned approval in ${repoRoot}`,
);
