import { readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const fail = (message) => {
  console.error(`[verify-channel-resolution-contract] ${message}`);
  process.exit(1);
};
const indexOf = (source, marker) => {
  const index = source.indexOf(marker);
  if (index === -1) fail(`missing marker: ${marker}`);
  return index;
};
const assertOrder = (source, markers) => {
  let previous = -1;
  for (const marker of markers) {
    const current = indexOf(source, marker);
    if (current <= previous) fail(`marker order drift around: ${marker}`);
    previous = current;
  }
};

const resolution = read('crates/modules/rustok-channel/src/resolution.rs');
const service = read('crates/modules/rustok-channel/src/services/channel_service.rs');
const postgres = read('crates/modules/rustok-channel/tests/lifecycle_invariants_postgres.rs');
const plan = read('crates/modules/rustok-channel/docs/implementation-plan.md');
const docs = read('crates/modules/rustok-channel/docs/README.md');
const readme = read('crates/modules/rustok-channel/README.md');
const registry = read('docs/modules/registry.md');

assertOrder(resolution, [
  'stage: ResolutionStage::HeaderId',
  'stage: ResolutionStage::HeaderSlug',
  'stage: ResolutionStage::Query',
  'stage: ResolutionStage::Host',
  'self.resolve_policies(db, facts, &mut trace).await?',
  '.get_default_channel_on(db, facts.tenant_id)',
]);

assertOrder(resolution, [
  'service.begin_resolution_snapshot().await?',
  '.resolve_on(&txn, facts).await?',
  'txn.commit().await?',
]);
assertOrder(service, [
  '.order_by_desc(channel_target::Column::IsPrimary)',
  '.order_by_asc(channel_target::Column::CreatedAt)',
  '.order_by_asc(channel_target::Column::Id)',
]);

for (const marker of [
  'IsolationLevel::RepeatableRead',
  'AccessMode::ReadOnly',
  'self.build_channel_details(db, vec![channel_model])',
]) {
  if (!service.includes(marker)) fail(`owner snapshot is missing: ${marker}`);
}
if (!postgres.includes('verify_resolution_reads_one_committed_snapshot(&db).await?')) {
  fail('PostgreSQL regression must cover a write between selection and hydration');
}

for (const marker of [
  'ChannelResolutionOrigin::Host',
  'ChannelResolutionOrigin::Policy',
  'ChannelResolutionOrigin::Default',
  'No tenant-scoped typed resolution policies are configured yet after built-in target slices.',
]) {
  if (!resolution.includes(marker)) fail(`resolution source missing contract marker: ${marker}`);
}

for (const source of [plan, docs, readme, registry]) {
  if (!source.includes('built-in host fast-path')) fail('docs must record the built-in host fast-path decision');
  if (!source.includes('explicit selectors -> built-in host slice -> typed policies -> explicit default -> unresolved')) {
    fail('docs must keep canonical resolution order in sync');
  }
}

if (!plan.includes('The built-in host fast-path is retained: explicit selectors -> built-in host slice -> typed policies -> explicit default -> unresolved.')) {
  fail('implementation plan must record the built-in host fast-path decision');
}
if (!plan.includes('verify:channel:resolution-contract')) fail('implementation plan must mention the resolution contract verifier');
if (!registry.includes('verify:channel:resolution-contract')) fail('central registry must mention the resolution contract verifier');

console.log('[verify-channel-resolution-contract] Channel resolution order and built-in host fast-path decision are source-locked');
