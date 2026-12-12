import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

// The module exports are functions; the CLI body runs only when the file is the entry point, so
// importing it here evaluates no check.
import { compare, manifestSlugs, requiredFeatures } from './modules-manifest-features.mjs';

const manifest = (modules, extra = '') => `
schema = 2
[build]
profile = "release"

[modules]
${modules}
${extra}
`;

const server = (defaults) => `
[features]
default = [
${defaults.map((feature) => `    "${feature}",`).join('\n')}
]
mod-party = ["dep:rustok-party"]
mod-billing = ["dep:rustok-billing"]
mod-ai = ["dep:rustok-ai"]
`;

test('a declared module with an entry type needs its feature in the default build', () => {
  const result = compare(
    manifest('party = { crate = "rustok-party", source = "path", path = "crates/modules/rustok-party" }'),
    server(['redis-cache']),
  );
  assert.deepEqual(result.missingFromDefault, ['mod-party']);
  assert.deepEqual(result.absentFromManifest, []);
});

test('a required module is compiled unconditionally and needs no feature', () => {
  const result = compare(
    manifest('cache = { crate = "rustok-cache", source = "path", path = "crates/modules/rustok-cache", required = true }'),
    server([]),
  );
  assert.deepEqual(result.missingFromDefault, []);
  assert.equal(result.required.size, 0);
  assert.deepEqual(result.packageErrors, []);
  // It is still a manifest slug, so a feature for it would not read as unexpected.
  assert.ok(manifestSlugs(manifest('cache = { crate = "rustok-cache", source = "path", required = true }')).has('cache'));
});

test('an extension is not required even though the default build compiles it', () => {
  // Runtime extensions are accounted for by a different registration seam.
  const result = compare(
    manifest('ai = { crate = "rustok-ai", source = "path", path = "crates/modules/rustok-ai", runtime = "extension" }'),
    server(['mod-ai']),
  );
  assert.deepEqual(result.missingFromDefault, []);
  assert.deepEqual(result.absentFromManifest, []);
  assert.deepEqual(result.packageErrors, []);
});

test('a compiled feature for a module the manifest never declares is unexpected', () => {
  const result = compare(manifest(''), server(['group']) +
    '\ngroup = ["cycle", "mod-billing"]\ncycle = ["group"]\n');
  assert.deepEqual(result.absentFromManifest, ['billing']);
  assert.equal(result.missingFromDefault.length, 0);
});

test('a missing declared package file is an error even if a feature exists', () => {
  const result = requiredFeatures(
    manifest('ghost_module = { crate = "ghost", source = "path", path = "crates/modules/ghost" }'),
    new Set(['mod-ghost_module']),
  );
  assert.equal(result.missingFeature.length, 0);
  assert.equal(result.required.size, 0);
  assert.equal(result.packageErrors.length, 1);
  assert.equal(result.packageErrors[0].slug, 'ghost_module');
  assert.match(result.packageErrors[0].reason, /rustok-module\.toml/);
});

test('the inline-table parser ignores comments and section headers', () => {
  const slugs = manifestSlugs(`
[modules]
# a domain module
party = { crate = "rustok-party", source = "path", depends_on = ["outbox", "tenant"] }

[settings]
default_enabled = ["party"]
`);
  assert.deepEqual([...slugs], ['party']);
});

test('resolves the declared package path, including slugs with underscores', () => {
  const result = compare(
    manifest('digital_key = { crate = "rustok-digital-key", source = "path", path = "crates/modules/rustok-digital-key" } # optional'),
    server([]) + '\nmod-digital_key = []\n',
  );
  assert.deepEqual(result.packageErrors, []);
  assert.deepEqual(result.missingFromDefault, ['mod-digital_key']);
});

test('shipped defaults cover every automatic connector through the feature group', () => {
  const shipped = readFileSync(new URL('../../modules.toml', import.meta.url), 'utf8');
  const cargo = readFileSync(new URL('../../apps/server/Cargo.toml', import.meta.url), 'utf8');
  const full = compare(shipped, cargo);
  assert.deepEqual(full.packageErrors, []);
  assert.deepEqual(full.missingFeature, []);
  assert.deepEqual(full.missingFromDefault, []);
  assert.deepEqual(full.absentFromManifest, []);
  for (const owner of ['order', 'blog', 'product', 'media']) {
    const feature = `mod-ai_${owner}_connector`;
    assert.ok(full.required.has(feature));
    assert.match(cargo, new RegExp(`native-default-connectors = \\[.*"${feature}"`));
    const changed = cargo.replace(/^(native-default-connectors = .*)$/m,
      (group) => group.replace(`"${feature}"`, ''));
    assert.deepEqual(compare(shipped, changed).missingFromDefault, [feature]);
  }
});
