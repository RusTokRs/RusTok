import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const guard = fileURLToPath(new URL('./verify-pricing-public-error.mjs', import.meta.url));
const repo = fileURLToPath(new URL('../../', import.meta.url));
const diagnostics = 'crates/modules/rustok-pricing/src/ports/diagnostics.rs';
const presentation = 'crates/modules/rustok-pricing/ports/src/error.rs';
const servicePresentation = 'crates/modules/rustok-pricing/src/error.rs';
const read = 'crates/modules/rustok-pricing/src/ports/read.rs';
const native = 'crates/modules/rustok-product/storefront/src/transport/native_server_adapter.rs';
const query = 'crates/modules/rustok-commerce/src/graphql/safe_query/source/rustok_pricing_shim.rs';
const files = [
  diagnostics,
  presentation,
  servicePresentation,
  read,
  native,
  query,
  'crates/modules/rustok-pricing/src/ports/write.rs',
  'crates/modules/rustok-pricing/src/tests/ports.rs',
  'crates/modules/rustok-commerce/src/graphql/mutations/pricing.rs',
];

function check(fixture) {
  const root = mkdtempSync(path.join(tmpdir(), 'pricing-public-error-'));
  try {
    for (const file of files) {
      const original = readFileSync(path.join(repo, file), 'utf8');
      const result = fixture?.file === file ? original.replace(fixture.from, fixture.to) : original;
      if (fixture?.file === file) assert.notEqual(result, original, `mutation must touch ${file}`);
      const target = path.join(root, file);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, result);
    }
    return spawnSync(process.execPath, [guard], {
      env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
      encoding: 'utf8',
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('guard accepts the split owner sources and actual Pricing consumers', () => {
  const result = check();
  assert.equal(result.status, 0, result.stderr);
});

for (const [name, file, from, to, diagnostic] of [
  ['dynamic owner validation copy', diagnostics, '"pricing request is invalid",',
    'String::from("unreviewed owner data"),', /Commerce: wrong outcome for CommerceError::InvalidPrice/],
  ['unconstrained owner policy message', diagnostics, "    message: &'static str,",
    '    message: String,', /owner policy must constrain code\/copy/],
  ['native raw error copy', native, 'rustok_pricing_ports::map_pricing_port_error(&error).to_string()',
    'error.to_string()', /native: payload\/metadata escape/],
  ['presentation that invents retries', presentation, 'retryable: owner_retryable,',
    'retryable: true,', /public presentation must preserve exact owner retryability/],
  ['query that invents retries', query, 'let retryable = self.error.retryable;',
    'let retryable = true;', /query facade must preserve exact owner retryability/],
  ['missing bounded logger for a single operation', read,
    'log_pricing_port_entry(&context, "resolve_product_price");',
    '// log_pricing_port_entry(&context, "resolve_product_price");',
    /resolve_product_price: owner entry must use the bounded logger/],
]) {
  test(`guard rejects ${name}`, () => {
    const result = check({ file, from, to });
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, diagnostic);
  });
}
