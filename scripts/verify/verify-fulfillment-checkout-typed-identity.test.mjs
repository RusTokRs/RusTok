import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const repo = fileURLToPath(new URL('../../', import.meta.url));
const verifier = fileURLToPath(new URL('./verify-fulfillment-checkout-typed-identity.mjs', import.meta.url));
const owner = 'crates/modules/rustok-fulfillment';
const contractPath = `${owner}/contracts/fulfillment-checkout-execution.json`;
const registryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';

function runCase(mutate = () => {}) {
  const root = mkdtempSync(join(tmpdir(), 'rustok-fulfillment-execution-id-'));
  function write(path, value) {
    const destination = join(root, path);
    mkdirSync(dirname(destination), { recursive: true });
    writeFileSync(destination, JSON.stringify(value));
  }
  try {
    mkdirSync(join(root, owner), { recursive: true });
    symlinkSync(join(repo, owner, 'src'), join(root, owner, 'src'), 'dir');
    const contract = JSON.parse(readFileSync(join(repo, contractPath), 'utf8'));
    const registry = JSON.parse(readFileSync(join(repo, registryPath), 'utf8'));
    const reference = registry.workflow_contracts.find((entry) => entry.port === contract.port);
    mutate({ contract, registry, reference, write });
    write(contractPath, contract);
    write(registryPath, registry);
    const result = spawnSync(process.execPath, [verifier], {
      env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
      encoding: 'utf8',
    });
    if (result.error) throw result.error;
    return result;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('Fulfillment checkout resolves the current owner and Commerce contract', () => {
  const result = runCase();
  assert.equal(result.status, 0, result.stderr);
});

for (const [label, mutate, expected] of [
  ['versioned owner ID', ({ contract }) => { contract.contract_id += '.v1'; },
    /Fulfillment owner execution identity/],
  ['competing consumer field', ({ reference }) => { reference.contract_version = `${reference.contract_id}.v1`; },
    /Commerce must bind exactly one current Fulfillment execution contract/],
  ['duplicate consumer record', ({ reference, registry }) => { registry.workflow_contracts.push({ ...reference }); },
    /Commerce must bind exactly one current Fulfillment execution contract/],
  ['stale contract path', ({ reference }) => { reference.contract = reference.contract.replace(/\.json$/, '-v1.json'); },
    /Commerce must bind exactly one current Fulfillment execution contract/],
  ['old owner file alias', ({ contract, write }) => { write(contractPath.replace(/\.json$/, '-v1.json'), contract); },
    /Fulfillment execution contract must not retain a versioned alias/],
]) {
  test(`Fulfillment checkout rejects ${label}`, () => {
    const result = runCase(mutate);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, expected);
  });
}
