#!/usr/bin/env node

import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const rootPath = configuredRoot
  ? path.resolve(configuredRoot)
  : fileURLToPath(new URL('../../', import.meta.url));
const read = (relativePath) => readFileSync(path.join(rootPath, relativePath), 'utf8');

const serverCargo = read('apps/server/Cargo.toml');
const distributionCargo = read('crates/modules/rustok-distribution/Cargo.toml');
const distributionSource = read('crates/modules/rustok-distribution/src/lib.rs');
const commerceCargo = read('crates/modules/rustok-commerce/Cargo.toml');
const aiCargo = read('crates/modules/rustok-ai/Cargo.toml');
const orderConnectorSource = read('crates/modules/rustok-ai-order-connector/src/module.rs');
const providerRuntime = read('apps/server/src/services/commerce_provider_runtime.rs');
const evidence = JSON.parse(
  read('crates/modules/rustok-commerce/contracts/evidence/server-ai-optional-dependency-source.json'),
);

const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const lineStartingWith = (source, prefix, label) => {
  const line = source.split(/\r?\n/).find((candidate) => candidate.trimStart().startsWith(prefix));
  if (!line) failures.push(`${label}: line starting with ${prefix} not found`);
  return line ?? '';
};

const serverModAi = lineStartingWith(serverCargo, 'mod-ai', 'server mod-ai feature');
const serverModCommerce = lineStartingWith(serverCargo, 'mod-commerce', 'server mod-commerce feature');
const serverAiDependency = lineStartingWith(serverCargo, 'rustok-ai =', 'server AI dependency');
const distributionModAi = lineStartingWith(distributionCargo, 'mod-ai', 'distribution mod-ai feature');
const distributionAiDependency = lineStartingWith(
  distributionCargo,
  'rustok-ai =',
  'distribution AI dependency',
);
const commerceAiDependency = commerceCargo
  .split(/\r?\n/)
  .find((candidate) => candidate.trimStart().startsWith('rustok-ai'));

requireText(serverModAi, 'dep:rustok-ai', 'server mod-ai dependency ownership');
requireText(serverModAi, 'rustok-distribution/mod-ai', 'server distribution AI feature');
requireText(serverAiDependency, 'optional = true', 'server optional AI dependency');
requireText(serverAiDependency, 'features = ["graphql"]', 'server AI GraphQL feature');
forbidText(serverModCommerce, 'mod-ai', 'Commerce-to-AI feature edge');
forbidText(serverModCommerce, 'dep:rustok-ai', 'Commerce-to-AI dependency edge');
forbidText(serverModCommerce, 'rustok-distribution/mod-ai', 'Commerce-to-distribution-AI edge');

requireText(distributionModAi, 'dep:rustok-ai', 'distribution mod-ai dependency ownership');
requireText(distributionAiDependency, 'optional = true', 'distribution optional AI dependency');
requireText(distributionSource, '#[cfg(feature = "mod-ai")]', 'distribution AI registration gate');
requireText(distributionSource, 'registry = registry.register(rustok_ai::AiModule);', 'distribution AI registration');
if (commerceAiDependency) {
  failures.push(`Commerce crate must not depend on AI: ${commerceAiDependency.trim()}`);
}

const serverOrderConnector = lineStartingWith(serverCargo, 'mod-ai_order_connector =', 'server connector feature');
const distributionOrderConnector = lineStartingWith(distributionCargo, 'mod-ai_order_connector =', 'distribution connector feature');
for (const feature of ['"mod-ai"', '"mod-order"']) {
  requireText(serverOrderConnector, feature, 'server Order connector owners');
  requireText(distributionOrderConnector, feature, 'distribution Order connector owners');
}
requireText(serverOrderConnector, 'rustok-distribution/mod-ai_order_connector', 'server connector delegation');
requireText(distributionSource, '#[cfg(feature = "mod-ai_order_connector")]', 'distribution Order connector registration gate');
requireText(distributionSource, 'registry.register(rustok_ai_order_connector::AiOrderConnectorModule)', 'distribution Order connector registration');
requireText(orderConnectorSource, 'SharedAiOrderStatusReaderFactory', 'Order connector installs read-only factory');
forbidText(providerRuntime, 'SharedAiOrderStatusPort', 'removed server Order checkout binding');
forbidText(aiCargo, 'rustok-order =', 'AI directly depending on Order');
forbidText(aiCargo, 'dep:rustok-order', 'AI directly selecting Order');

const serverProductConnector = lineStartingWith(serverCargo, 'mod-ai_product_connector =', 'server Product connector feature');
const distributionProductConnector = lineStartingWith(distributionCargo, 'mod-ai_product_connector =', 'distribution Product connector feature');
for (const feature of ['"mod-ai"', '"mod-product"']) {
  requireText(serverProductConnector, feature, 'server Product connector owners');
  requireText(distributionProductConnector, feature, 'distribution Product connector owners');
}
requireText(serverProductConnector, 'rustok-distribution/mod-ai_product_connector', 'server Product connector delegation');
requireText(distributionSource, '#[cfg(feature = "mod-ai_product_connector")]', 'distribution Product connector gate');
requireText(distributionSource, 'registry.register(rustok_ai_product_connector::AiProductConnectorModule)', 'distribution Product connector registration');
requireText(read('crates/modules/rustok-ai-product-connector/src/module.rs'), 'SharedAiProductCatalogFactory', 'Product connector publishes its factory');
forbidText(providerRuntime, 'SharedAiProductCatalog', 'removed server AI Product binding');
forbidText(aiCargo, 'dep:rustok-product-ports', 'AI directly selecting Product ports');

const collectRustFiles = (directory) => {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const entryPath = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...collectRustFiles(entryPath));
    else if (entry.isFile() && entry.name.endsWith('.rs')) files.push(entryPath);
  }
  return files;
};
const runtimePath = path.join(rootPath, 'apps/server/src/services/commerce_provider_runtime.rs');
for (const file of collectRustFiles(path.join(rootPath, 'apps/server/src'))) {
  if (path.resolve(file) === path.resolve(runtimePath)) continue;
  let source = readFileSync(file, 'utf8');
  // This one manifest fixture uses the actual optional AI entrypoint. It
  // is compiled only in tests and is individually gated behind mod-ai.
  if (path.resolve(file) === path.join(rootPath, 'apps/server/src/modules/manifest/tests.rs')) {
    const gatedFixture = /#\[cfg\(feature = "mod-ai"\)\][\r\n]+#\[test\][\r\n]+#\[serial\][\r\n]+fn selected_optional_ai_extension_keeps_runtime_toggle_protection\(\) \{[\s\S]*?[\r\n]\}/;
    source = source.replace(gatedFixture, (fixture) =>
      fixture.replace('.register(rustok_ai::AiModule)', ''),
    );
  }
  if (source.includes('rustok_ai::')) {
    failures.push(`server AI reference outside the guarded runtime file: ${path.relative(rootPath, file)}`);
  }
}

if (evidence.status !== 'server_ai_optional_dependency_source_unvalidated') {
  failures.push(`evidence status mismatch: ${evidence.status}`);
}
for (const [key, expected] of Object.entries({
  ai_dependency_optional: true,
  mod_ai_owns_dependency: true,
  mod_commerce_requires_mod_ai: false,
  non_default_ai_free_profile_source_complete: true,
})) {
  if (evidence.server_feature_contract?.[key] !== expected) {
    failures.push(`evidence server_feature_contract.${key} must be ${expected}`);
  }
}
for (const key of [
  'tests_run',
  'cargo_run',
  'cargo_tree_run',
  'format_run',
  'verifiers_run',
  'workflow_checks_run',
  'ci_run',
  'non_ai_server_compile_proven',
  'dependency_tree_absence_proven',
]) {
  if (evidence.validation?.[key] !== false) {
    failures.push(`evidence validation.${key} must remain false`);
  }
}

if (failures.length > 0) {
  console.error('Server optional AI dependency verification failed:');
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '✔ rustok-server gates rustok-ai behind mod-ai; mod-commerce and rustok-commerce remain AI-free, with execution evidence still open',
);
