import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  admitStorefrontSession as admit,
  getClientAuth,
  storefrontAccessToken,
} from '../../../../../packages/rustok-ui-auth/browser/index.ts';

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


test('duplicate, malformed and orphan legacy cookie observations fail closed', () => {
  const token = 'rustok-admin-token=token';
  const tenant = 'rustok-admin-tenant=shop';
  const valid = token + '; ' + tenant;
  assert.deepEqual(getClientAuth(valid), {token: 'token', tenant: 'shop'});
  assert.equal(storefrontAccessToken(valid, 'shop'), 'token');
  assert.equal(storefrontAccessToken(valid, 'other'), undefined);
  assert.equal(storefrontAccessToken(valid, null), undefined);
  for (const source of [
    token,
    valid + '; ' + token,
    valid + '; rustok-admin-tenant=other',
    'rustok-admin-token=%ZZ; ' + tenant,
    token + '; rustok-admin-tenant=%ZZ',
    'rustok-admin-token=%00; ' + tenant,
    'rustok-admin-token=' + 'a'.repeat(16385) + '; ' + tenant,
    token + '; rustok-admin-tenant=shop%20other',
  ]) {
    const session = getClientAuth(source);
    assert.equal(session.invalid, true, source.slice(0, 80));
    assert.equal(admit(session, 'shop'), false);
    assert.equal(storefrontAccessToken(source, 'shop'), undefined);
  }
  assert.equal(admit(getClientAuth(''), 'shop'), true);
});

test('SSR and browser use one tenant-bound credential admission', () => {
  const auth = readFileSync(new URL('./auth-session.tsx', import.meta.url), 'utf8');
  const server = readFileSync(new URL('./auth.server.ts', import.meta.url), 'utf8');
  assert.match(auth, /import \{ admitStorefrontSession, getClientAuth/);
  assert.match(server, /storefrontAccessToken\(\(await headers\(\)\)\.get\("cookie"\)/);
  for (const route of [
    'account/page.tsx', 'account/profile-avatar-action.ts', 'account/profile-locale-action.ts',
    'products/[slug]/page.tsx', 'forum/t/[...slug]/page.tsx', 'forum/c/[slug]/page.tsx'
  ]) {
    const code = readFileSync(new URL('../../app/[locale]/' + route, import.meta.url), 'utf8');
    assert.match(code, /await readStorefrontAccessToken\(/, route);
    assert.doesNotMatch(code, /ADMIN_TOKEN_KEY|ADMIN_USER_KEY|cookieTenant/, route);
  }
});

test('blog comments fence submit and completion against the shared current viewer', () => {
  const blog = readFileSync(new URL('../../../packages/rustok-blog/src/components/blog-comment-composer.tsx', import.meta.url), 'utf8');
  assert.match(blog, /useStorefrontAuth\(\)/);
  assert.doesNotMatch(blog, /getClientAuth/);
  assert.match(blog, /tenantSlug === auth\.tenantSlug/);
  assert.match(blog, /!scopedToken \|\| !auth\.isCurrent\(\)/);
  assert.match(blog, /auth\.isCurrent\(\) && onCommentSubmitted/);
});
