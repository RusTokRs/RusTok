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

function withFixture(mutate, check) {
  const root = mkdtempSync(join(tmpdir(), 'newsletter-fba-'));
  const read = (relative) => readFileSync(new URL(owner + relative, repository), 'utf8');
  const write = (relative, data) => {
    const path = join(root, owner, relative);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, data);
  };
  try {
    const fixture = { registry: JSON.parse(read(registryPath)), manifest: read(manifestPath) };
    fixture.module = read('src/module.rs');
    mutate(fixture);
    for (const path of ['src/ports/mod.rs', 'src/lib.rs', 'ports/src/lib.rs', 'ports/src/embedded.rs']) write(path, read(path));
    write('src/module.rs', fixture.module);
    write(registryPath, JSON.stringify(fixture.registry));
    write(manifestPath, fixture.manifest);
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
  ['missing host registration', (fixture) => { fixture.module = fixture.module.replace('rustok_newsletter_ports::embedded::NewsletterCampaignFactory(', 'other_factory('); },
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
