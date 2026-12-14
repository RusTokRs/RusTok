import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const repoRoot = process.cwd();
const script = path.join(repoRoot, 'scripts/verify/verify-search-fba-runtime-contract.mjs');
const fixtureFiles = [
  'crates/modules/rustok-search/contracts/search-fba-registry.json',
  'crates/modules/rustok-search/contracts/evidence/search-runtime-contract-smoke.json',
  'crates/modules/rustok-search/src/ports.rs',
  'crates/modules/rustok-search/src/pg_engine.rs',
  'crates/modules/rustok-search/src/suggestions.rs',
  'crates/modules/rustok-search/README.md',
  'crates/modules/rustok-search/docs/implementation-plan.md',
  'docs/modules/registry.md',
];
function assert(condition, message) {
  if (!condition) {
    console.error(`[verify-search-fba-runtime-contract.test] ${message}`);
    process.exit(1);
  }
}
function run(root = repoRoot) {
  return spawnSync(process.execPath, [script], {
    cwd: repoRoot,
    env: { ...process.env, SEARCH_FBA_ROOT: root },
    encoding: 'utf8',
  });
}
function copyFixture() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'search-fba-runtime-contract-'));
  for (const file of fixtureFiles) {
    const target = path.join(tmp, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(repoRoot, file), target);
  }
  return tmp;
}

const success = run();
assert(success.status === 0, `expected repository fixture to pass\nSTDOUT:\n${success.stdout}\nSTDERR:\n${success.stderr}`);

const reordered = copyFixture();
const portsPath = path.join(reordered, 'crates/modules/rustok-search/src/ports.rs');
const ports = fs.readFileSync(portsPath, 'utf8');
fs.writeFileSync(
  portsPath,
  ports
    .replace(
      '        context.require_policy(PortCallPolicy::read())?;',
      '        request.locale.get_or_insert_with(|| context.locale.clone());\n        context.require_policy(PortCallPolicy::read())?;',
    )
    .replace(
      '        request.locale.get_or_insert_with(|| context.locale.clone());\n        self.search(request)',
      '        self.search(request)',
    ),
);
const reorderedResult = run(reordered);
assert(reorderedResult.status !== 0, 'expected reordered policy/locale markers to fail');
assert(reorderedResult.stderr.includes('locale fallback must happen after read policy'), `expected order failure, got ${reorderedResult.stderr}`);

const missingDoc = copyFixture();
const readmePath = path.join(missingDoc, 'crates/modules/rustok-search/README.md');
fs.writeFileSync(readmePath, fs.readFileSync(readmePath, 'utf8').replaceAll('contracts/evidence/search-runtime-contract-smoke.json', 'contracts/evidence/removed.json'));
const docResult = run(missingDoc);
assert(docResult.status !== 0, 'expected missing README evidence reference to fail');
assert(docResult.stderr.includes('README'), `expected README failure, got ${docResult.stderr}`);

const legacyContract = copyFixture();
const legacyContractPath = path.join(legacyContract, 'crates/modules/rustok-search/contracts/evidence/search-runtime-contract-smoke.json');
const legacy = JSON.parse(fs.readFileSync(legacyContractPath, 'utf8'));
legacy.contract_version = `${legacy.contract_id}.v1`;
fs.writeFileSync(legacyContractPath, JSON.stringify(legacy, null, 2));
const legacyResult = run(legacyContract);
assert(legacyResult.status !== 0 && legacyResult.stderr.includes('runtime contract identity drift'),
  `expected a version alias to be rejected, got ${legacyResult.stderr}`);

console.log('[verify-search-fba-runtime-contract.test] fixture coverage passed');
