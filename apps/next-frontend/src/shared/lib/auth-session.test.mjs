import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('./auth-session.tsx', import.meta.url), 'utf8');
const start = source.indexOf('function admitStorefrontSession(');
const end = source.indexOf('\n\ntype StorefrontAuth', start);
assert.ok(start >= 0 && end > start);
const admit = compileFunction(
  stripTypeScriptTypes(source.slice(start, end)) + '\nreturn admitStorefrontSession;',
)();

test('host tenant is required even for an anonymous observation', () => {
  assert.equal(admit({ token: '', tenant: '' }, 'shop'), true);
  assert.equal(admit({ token: '', tenant: '' }, null), false);
  assert.equal(admit({ token: '', tenant: '' }, ' '), false);
  assert.equal(admit(null, 'shop'), false);
});

test('orphaned and foreign credentials never authorize a storefront viewer', () => {
  assert.equal(admit({ token: 'bearer', tenant: '' }, 'shop'), false);
  assert.equal(admit({ token: 'bearer', tenant: 'other' }, 'shop'), false);
  assert.equal(admit({ token: '', tenant: 'other' }, 'shop'), false);
  assert.equal(admit({ token: 'bearer', tenant: 'shop' }, null), false);
  assert.equal(admit({ token: 'bearer', tenant: 'shop' }, 'shop'), true);
});

test('forum uses the host observation and no independent cookie subscription', () => {
  const forum = readFileSync(new URL('../../../packages/rustok-forum/src/components/use-forum-auth.ts', import.meta.url), 'utf8');
  assert.match(forum, /useStorefrontAuth\(\)/);
  assert.doesNotMatch(forum, /getClientAuth|addEventListener/);
  assert.match(forum, /tenantSlug !== auth\.tenantSlug/);
});
