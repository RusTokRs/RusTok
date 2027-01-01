import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { ownerFbaModules, OwnerFbaRuntimeOrderError, verifyOwnerFbaRuntimeOrder } from './verify-owner-fba-runtime-order.mjs';

const repoRoot = process.cwd();
const files = ownerFbaModules.flatMap((module) => {
  const registryPath = `crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`;
  const registry = JSON.parse(fs.readFileSync(path.join(repoRoot, registryPath), 'utf8'));
  return [registryPath, registry.evidence.runtime_order_smoke, registry.in_process_provider_impl.source, registry.in_process_provider_impl.declaration_source].filter(Boolean);
});

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'owner-fba-runtime-order-'));
  for (const file of files) {
    const target = path.join(root, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(repoRoot, file), target);
  }
  return root;
}

function expectFailure(root, pattern) {
  try {
    verifyOwnerFbaRuntimeOrder({ root });
  } catch (error) {
    if (error instanceof OwnerFbaRuntimeOrderError && pattern.test(error.message)) return;
    throw error;
  }
  throw new Error(`expected failure matching ${pattern}`);
}

verifyOwnerFbaRuntimeOrder();

const missingIdempotency = fixture();
const comments = path.join(missingIdempotency, 'crates/modules/rustok-comments/src/ports.rs');
fs.writeFileSync(comments, fs.readFileSync(comments, 'utf8').replace('context.require_policy(PortCallPolicy::write())?;', '/* removed */'));
expectFailure(missingIdempotency, /comments\.create_comment source marker missing/);

const fallbackDrift = fixture();
const regionSmokePath = path.join(fallbackDrift, 'crates/modules/rustok-region/contracts/evidence/region-provider-runtime-order-smoke.json');
const regionSmoke = JSON.parse(fs.readFileSync(regionSmokePath, 'utf8'));
regionSmoke.degraded_modes = regionSmoke.degraded_modes.slice(1);
fs.writeFileSync(regionSmokePath, `${JSON.stringify(regionSmoke, null, 2)}\n`);
expectFailure(fallbackDrift, /region degraded mode drift/);

const threadWriteWithoutFence = fixture();
try {
  const sourcePath = path.join(threadWriteWithoutFence, 'crates/modules/rustok-comments/src/ports.rs');
  const source = fs.readFileSync(sourcePath, 'utf8');
  const start = source.lastIndexOf('async fn set_thread_status(');
  const fence = 'idempotency::lock_current(&txn, lease)';
  assert.ok(start >= 0 && source.slice(start).includes(fence));
  fs.writeFileSync(sourcePath, source.slice(0, start) + source.slice(start).replace(fence, 'missing_fence(&txn, lease)'));
  expectFailure(threadWriteWithoutFence, /comments\.set_thread_status source marker missing: idempotency::lock_current/);
} finally {
  fs.rmSync(threadWriteWithoutFence, { recursive: true, force: true });
}

const outboxDeclaration = fixture();
try {
  const sourcePath = path.join(outboxDeclaration, 'crates/modules/rustok-outbox/ports/src/lib.rs');
  const source = fs.readFileSync(sourcePath, 'utf8');
  fs.writeFileSync(sourcePath, source.replace('require_policy(PortCallPolicy::write())', 'require_policy(PortCallPolicy::read())'));
  expectFailure(outboxDeclaration, /outbox support source marker missing: require_policy/);
} finally {
  fs.rmSync(outboxDeclaration, { recursive: true, force: true });
}

const wrongMediaImplementation = fixture();
try {
  const registryPath = path.join(wrongMediaImplementation, 'crates/modules/rustok-media/contracts/media-fba-registry.json');
  const registry = JSON.parse(fs.readFileSync(registryPath, 'utf8'));
  delete registry.in_process_provider_impl.marker;
  fs.writeFileSync(registryPath, JSON.stringify(registry));
  expectFailure(wrongMediaImplementation, /media\.get_translations source marker missing: require_media_read_policy/);
} finally {
  fs.rmSync(wrongMediaImplementation, { recursive: true, force: true });
}

for (const module of ['region', 'media', 'outbox']) {
  const root = fixture();
  try {
    const registryPath = path.join(root, `crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`);
    const registry = JSON.parse(fs.readFileSync(registryPath, 'utf8'));
    const smokePath = path.join(root, registry.evidence.runtime_order_smoke);
    const smoke = JSON.parse(fs.readFileSync(smokePath, 'utf8'));
    const pattern = new RegExp(`${module} smoke must use only the current contract identity`);

    fs.writeFileSync(smokePath, JSON.stringify({ ...smoke, contract_version: `${smoke.contract_id}.v1` }));
    expectFailure(root, pattern);

    // Agreement between registry and smoke alone cannot make a stale identity valid.
    const oldId = `${smoke.contract_id}.v1`;
    fs.writeFileSync(registryPath, JSON.stringify({ ...registry, contract_id: oldId }));
    fs.writeFileSync(smokePath, JSON.stringify({ ...smoke, contract_id: oldId }));
    expectFailure(root, pattern);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

console.log('owner FBA runtime-order fixture regressions passed');
