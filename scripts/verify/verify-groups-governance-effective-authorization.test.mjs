import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const repo = new URL('../../', import.meta.url);
const verifier = fileURLToPath(new URL('./verify-groups-governance-effective-authorization.mjs', import.meta.url));
const owner = 'crates/modules/rustok-groups';
const governance = `${owner}/src/governance.rs`;

function run(mutate) {
  const root = mkdtempSync(join(tmpdir(), 'groups-governance-source-'));
  try {
    for (const file of [
      governance,
      `${owner}/src/membership_enforcement_transaction.rs`,
      `${owner}/src/graphql_governance.rs`,
      `${owner}/contracts/groups-fba-registry.json`,
      `${owner}/docs/implementation-plan.md`,
    ]) {
      const source = readFileSync(new URL(file, repo), 'utf8');
      const target = join(root, file);
      mkdirSync(dirname(target), { recursive: true });
      const changed = file === governance && mutate ? mutate(source) : source;
      if (file === governance && mutate) assert.notEqual(changed, source);
      writeFileSync(target, changed);
    }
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

test('Governance accepts the ordered tenant-scoped batches', () => {
  const result = run();
  assert.equal(result.status, 0, result.stderr);
});

for (const [label, mutate, expected] of [
  ['commented enforcement tenant scope',
    (s) => s.replace('.filter(membership_enforcement::Column::TenantId.eq(tenant_id))', '// $&'),
    /lock sequence: missing or out of order .*TenantId/],
  ['enforcement lookup outside the locked membership set',
    (s) => s.replace('.filter(membership_enforcement::Column::MembershipId.is_in(membership_ids))', ''),
    /lock sequence: missing or out of order .*MembershipId\.is_in/],
  ['unordered enforcement rows',
    (s) => s.replace('order_by_asc(membership_enforcement::Column::MembershipId)', 'order_by_desc(membership_enforcement::Column::MembershipId)'),
    /lock sequence: missing or out of order .*order_by_asc/],
  ['no row lock on the enforcement query',
    (s) => s.replace(/(\.order_by_asc\(membership_enforcement::Column::MembershipId\);[\s\S]*?)query = query\.lock_exclusive\(\);/, '$1// no row lock'),
    /lock sequence: missing or out of order .*lock_exclusive/],
  ['enforcement batch not executed',
    (s) => s.replace(/(\.order_by_asc\(membership_enforcement::Column::MembershipId\);[\s\S]*?)query\.all\(transaction\)\.await\?;/, '$1// query not executed'),
    /lock sequence: missing or out of order .*all\(transaction\)/],
]) {
  test(`Governance rejects ${label}`, () => {
    const result = run(mutate);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, expected);
  });
}
