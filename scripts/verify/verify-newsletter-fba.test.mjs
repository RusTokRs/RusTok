import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, sep } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

import { verifyNewsletterFba } from './verify-newsletter-fba.mjs';

const repository = new URL('../../', import.meta.url);
const owner = 'crates/modules/rustok-newsletter/';
const manifestPath = 'rustok-module.toml';
const registryPath = 'contracts/newsletter-fba-registry.json';
const inventoryPath = 'crates/utils/rustok-migrations/src/lib.rs';
const manifests = {
  server: 'apps/server/Cargo.toml',
  installer: 'crates/utils/rustok-installer-persistence/Cargo.toml',
  migrator: 'crates/utils/rustok-migrations/Cargo.toml',
  owner: owner + 'Cargo.toml',
  portable: owner + 'ports/Cargo.toml',
  embedded: owner + 'embedded/Cargo.toml',
};

function withFixture(mutate, check) {
  const root = mkdtempSync(join(tmpdir(), 'newsletter-fba-'));
  const readRoot = (relative) => readFileSync(new URL(relative, repository), 'utf8');
  const read = (relative) => readRoot(owner + relative);
  const write = (relative, data) => {
    const path = join(root, relative);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, data);
  };
  try {
    const fixture = { registry: JSON.parse(read(registryPath)), manifest: read(manifestPath) };
    fixture.module = read('src/module.rs');
    fixture.inventory = readRoot(inventoryPath);
    fixture.cargo = Object.fromEntries(Object.entries(manifests).map(([label, path]) => [label, readRoot(path)]));
    mutate(fixture);
    for (const path of ['src/ports/mod.rs', 'src/lib.rs', 'ports/src/lib.rs', 'embedded/src/lib.rs']) write(owner + path, read(path));
    write(owner + 'src/module.rs', fixture.module);
    write(inventoryPath, fixture.inventory);
    write(owner + registryPath, JSON.stringify(fixture.registry));
    write(owner + manifestPath, fixture.manifest);
    for (const [label, path] of Object.entries(manifests)) write(path, fixture.cargo[label]);
    check(() => verifyNewsletterFba({ root: pathToFileURL(root + sep) }));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('Newsletter advertises the current embedded campaign contract only', () => {
  withFixture(() => {}, (verify) => assert.doesNotThrow(verify));
});

for (const [label, mutate, expected] of [
  ['retired ID', ({ registry }) => { registry.contract_id += '.v1'; },
    /Newsletter campaign registry contract identity drift/],
  ['duplicate identity field', ({ registry }) => { registry.contract_version = registry.contract_id; },
    /Newsletter campaign registry contract identity drift/],
  ['different manifest ID', (fixture) => { fixture.manifest = fixture.manifest.replace('newsletter.campaign', 'newsletter.other'); },
    /Newsletter manifest must resolve one current campaign contract/],
  ['runtime package as contract', ({ registry }) => { registry.ports[0].package = 'rustok-newsletter'; },
    /Newsletter campaign registry does not match the owner port surface/],
  ['invented operation', ({ registry }) => { registry.ports[0].operations.push('send_campaign'); },
    /Newsletter campaign registry does not match the owner port surface/],
  ['native host dependency in portable ports', (fixture) => { fixture.cargo.portable += '\nrustok-core.workspace = true\n'; },
    /Newsletter portable package must not link native host registration/],
  ['native API feature in portable ports', (fixture) => { fixture.cargo.portable = fixture.cargo.portable.replace('rustok-api.workspace = true', 'rustok-api = { workspace = true, features = ["runtime"] }'); },
    /Newsletter portable package must not link native host registration/],
  ['owner dependency in embedded bridge', (fixture) => { fixture.cargo.embedded += '\nrustok-newsletter.workspace = true\n'; },
    /Newsletter native bridge must use portable contracts without owner runtime/],
  ['missing host registration', (fixture) => { fixture.module = fixture.module.replace('rustok_newsletter_embedded::NewsletterCampaignFactory(', 'other_factory('); },
    /Newsletter campaign host registration drift/],
  ['unproven readiness', ({ registry }) => { registry.status = 'boundary_ready'; },
    /Newsletter campaign registry must not claim production readiness/],
  ['unproven full context policy', ({ registry }) => { registry.runtime_evidence.port_context_policy = 'enforced'; },
    /Newsletter campaign registry must not claim production readiness/],
  ['unproven fallback profile', (fixture) => { fixture.manifest += 'fallback_profiles = ["embedded_disabled_noop"]\n'; },
    /Newsletter campaign registry must not claim production readiness/],
]) {
  test(`Newsletter rejects ${label}`, () => {
    withFixture(mutate, (verify) => assert.throws(verify, expected));
  });
}


function replaceFeatureEdge(fixture, manifest, from, to) {
  assert.ok(fixture.cargo[manifest].includes(from));
  fixture.cargo[manifest] = fixture.cargo[manifest].replace(from, to);
}

for (const [manifest, edge] of [
  ['server', '"rustok-installer-persistence/newsletter-schema"'],
  ['installer', '"rustok-migrations/newsletter-schema"'],
  ['migrator', '"dep:rustok-newsletter"'],
  ['owner', '"dep:sea-orm-migration"'],
]) {
  test(`Newsletter rejects a missing migration edge in the ${manifest} manifest`, () => {
    withFixture((fixture) => replaceFeatureEdge(fixture, manifest, edge, '"unrelated"'),
      (verify) => assert.throws(verify, /Newsletter migration wiring/));
  });
}

test('Newsletter rejects migration wiring only present in the default server feature', () => {
  withFixture((fixture) => {
    const edge = '"rustok-installer-persistence/newsletter-schema"';
    replaceFeatureEdge(fixture, 'server', edge, '"unrelated"');
    replaceFeatureEdge(fixture, 'server', 'default = [', `default = [${edge},`);
  }, (verify) => assert.throws(verify, /mod-newsletter must enable/));
});

test('Newsletter accepts a package-local server feature alias to the migration feature', () => {
  withFixture((fixture) => {
    const edge = '"rustok-installer-persistence/newsletter-schema"';
    replaceFeatureEdge(fixture, 'server', edge, '"newsletter-boot-schema"');
    replaceFeatureEdge(fixture, 'server', '[features]', `[features]\nnewsletter-boot-schema = [${edge}]`);
  }, (verify) => assert.doesNotThrow(verify));
});

test('Newsletter rejects the migration owner reference if it only appears in a comment', () => {
  withFixture((fixture) => {
    const entry = /#\[cfg\(feature = "newsletter-schema"\)\]\s*super::ModuleMigrationSource::from_source\([^)]*NewsletterMigrationSource[^)]*\),/;
    assert.match(fixture.inventory, entry);
    fixture.inventory = fixture.inventory.replace(entry, (content) => `/* ${content} */`);
  }, (verify) => assert.throws(verify, /canonical inventory must select the Newsletter owner source once/));
});
