import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { OrchestratorFbaRuntimeOrderError, verifyOrchestratorFbaRuntimeOrder } from './verify-orchestrator-fba-runtime-order.mjs';

const repoRoot = process.cwd();
const files = [
  'crates/modules/rustok-ai/contracts/ai-fba-registry.json',
  'crates/modules/rustok-ai/contracts/evidence/ai-orchestrator-runtime-order-smoke.json',
  'crates/modules/rustok-ai/src/router.rs',
  'crates/modules/rustok-ai/src/direct.rs',
  'crates/modules/rustok-ai/admin/src/transport/mod.rs',
  'crates/modules/rustok-ai/admin/src/ui/leptos.rs',
  'crates/modules/rustok-page-builder/contracts/page-builder-fba-registry.json',
  'crates/modules/rustok-page-builder/contracts/evidence/page-builder-orchestrator-runtime-order-smoke.json',
  'crates/modules/rustok-page-builder/src/service.rs',
  'crates/modules/rustok-page-builder/src/transport.rs',
  'crates/modules/rustok-page-builder/src/adapters.rs',
];

const aiRegistry = JSON.parse(fs.readFileSync(path.join(repoRoot, files[0]), 'utf8'));
for (const adapter of aiRegistry.support_adapters) files.push(adapter.registry, adapter.runtime_binding);

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'orchestrator-fba-'));
  for (const file of new Set(files)) {
    const target = path.join(root, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(repoRoot, file), target);
  }
  return root;
}

function expectFailure(root, pattern) {
  try {
    verifyOrchestratorFbaRuntimeOrder({ root });
  } catch (error) {
    if (error instanceof OrchestratorFbaRuntimeOrderError && pattern.test(error.message)) return;
    throw error;
  }
  throw new Error(`expected failure matching ${pattern}`);
}

verifyOrchestratorFbaRuntimeOrder();

const missingRegistration = fixture();
const mediaBinding = path.join(missingRegistration, 'crates/modules/rustok-ai/src/direct_domain_media.rs');
fs.writeFileSync(mediaBinding, fs.readFileSync(mediaBinding, 'utf8').replaceAll('register_media_ai_vertical_handlers', 'removed_registration'));
expectFailure(missingRegistration, /ai runtime binding lacks register_media_ai_vertical_handlers/);

const publishOrderDrift = fixture();
const servicePath = path.join(publishOrderDrift, 'crates/modules/rustok-page-builder/src/service.rs');
fs.writeFileSync(servicePath, fs.readFileSync(servicePath, 'utf8').replace('self.admit(context, BuilderCapabilityKind::Publish)', 'self.admit(context, BuilderCapabilityKind::Tree)'));
expectFailure(publishOrderDrift, /page-builder guarded publish source marker missing/);

console.log('orchestrator FBA runtime-order fixture regressions passed');

const sharedAdmissionDrift = fixture();
const sharedServicePath = path.join(sharedAdmissionDrift, 'crates/modules/rustok-page-builder/src/service.rs');
fs.writeFileSync(sharedServicePath, fs.readFileSync(sharedServicePath, 'utf8').replace('ensure_capability(&self.flags, capability)?;', '/* shared rollout guard removed */'));
expectFailure(sharedAdmissionDrift, /page-builder shared admission source marker missing/);
