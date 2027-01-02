import { createServer } from 'node:http';
import { expect, test, type Page } from '@playwright/test';
import { encodeRustokRefreshCredential } from '../../src/shared/api/auth-session';

const tenantId = 'a1111111-1111-4111-8111-111111111111';
const sessionId = 'a2222222-2222-4222-8222-222222222222';
const actorId = 'a3333333-3333-4333-8333-333333333333';
const email = 'admin@example.test';
const brandId = 'a4444444-4444-4444-8444-444444444444';
const categoryId = 'a6666666-6666-4666-8666-666666666666';
const invitationId = 'a7777777-7777-4777-8777-777777777777';

// Keep bounded evidence from every document, including the full navigation
// from Auth.js sign-in to the authenticated dashboard. No URL query, CSS
// value, script sample or user data is retained.
async function observeStrictPolicy(page: Page) {
  type Violation = {
    directive: string; tag: string; slot: string;
    blockedKind: string; source: string; line: number; column: number;
  };
  const violations: Violation[] = [];
  const documents: { status: number; nonce: boolean; strict: boolean; noStore: boolean }[] = [];
  await page.exposeBinding('__navigationCspViolation', (_source, violation) => {
    if (violations.length < 40) violations.push(violation);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', event => {
      if (event.disposition !== 'enforce') return;
      const target = event.target instanceof Element ? event.target : null;
      void (window as unknown as {
        __navigationCspViolation: (value: Violation) => Promise<void>
      }).__navigationCspViolation({
        directive: event.effectiveDirective,
        tag: target?.tagName ?? 'document',
        slot: target?.getAttribute('data-slot')?.slice(0, 64) ?? '',
        blockedKind: ['eval', 'wasm-eval', 'inline'].includes(event.blockedURI) ? event.blockedURI : 'resource',
        source: (() => {
          try {
            const url = new URL(event.sourceFile);
            return url.origin === location.origin && /^\/_next\/static\/chunks\/[a-zA-Z0-9._/-]+$/.test(url.pathname)
              ? url.pathname.slice(0, 160)
              : 'other';
          } catch { return 'other'; }
        })(),
        line: event.lineNumber,
        column: event.columnNumber
      });
    });
  });
  page.on('response', response => {
    const request = response.request();
    if (request.resourceType() !== 'document' || response.status() !== 200) return;
    const headers = response.headers();
    const policy = headers['content-security-policy'] ?? '';
    documents.push({
      status: response.status(),
      nonce: /'nonce-[^']+'/.test(policy),
      strict: policy.includes("script-src-attr 'none'") &&
        policy.includes("style-src-attr 'none'") &&
        !/unsafe-inline|unsafe-eval/.test(policy),
      noStore: (headers['cache-control'] ?? '').includes('no-store')
    });
  });
  return async () => {
    await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
    expect(documents.length).toBeGreaterThanOrEqual(2);
    expect(documents.every(document => document.nonce && document.strict && document.noStore), 'All successful HTML navigations need enforced CSP').toBe(true);
    expect(violations, 'Unexplained browser CSP violations').toEqual([]);
  };
}

test('login only asks for a tenant when selection is enabled', async ({
  page
}) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'login');
  await checkPolicy();
});

test('admission and owner navigation follow the current module policy and MCP permission', async ({
  page
}) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'navigation');
  await checkPolicy();
});

test('authenticated sidebar disclosures preserve keyboard and ARIA behavior under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'shell');
  await checkPolicy();
});

test('both account menus support keyboard dismissal and confirmed logout under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'account');
  await checkPolicy();
});

test('authenticated command palette modal, focus and theme shortcuts under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'palette-modal');
  await checkPolicy();
});

test('authenticated command palette fences delayed owner search and tracks selection under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'palette-search');
  await checkPolicy();
});

test('authenticated command palette navigates admitted commands only under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'palette-navigation');
  await checkPolicy();
});

test('mobile navigation sheet uses native focus, dismissal and current routes under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'mobile-sidebar');
  await checkPolicy();
});

test('mobile information sheet retains right-side modal and focus behavior under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'mobile-infobar');
  await checkPolicy();
});

test('collapsed sidebar labels escape the viewport and preserve keyboard and hover under strict CSP', async ({ page }) => {
  const verify = await observeStrictPolicy(page);
  await runWithFixture(page, 'sidebar-tooltip');
  await verify();
});

test('category confirmation is native, non-destructive by default and receipt-fenced under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'category-confirmation');
  await checkPolicy();
});

test('invitation revocation uses the same native confirmation and owner receipt under strict CSP', async ({ page }) => {
  const checkPolicy = await observeStrictPolicy(page);
  await runWithFixture(page, 'invitation-confirmation');
  await checkPolicy();
});

async function runWithFixture(page: Page, scenario: 'login' | 'navigation' | 'shell' | 'account' | 'palette-modal' | 'palette-search' | 'palette-navigation' | 'mobile-sidebar' | 'mobile-infobar' | 'sidebar-tooltip' | 'category-confirmation' | 'invitation-confirmation') {
  let loginMode: 'select' | 'fixed' | 'unavailable' = 'select';
  let brandEnabled = true;
  let mcpAllowed = false;
  let brandReads = 0;
  let logoutRequests = 0;
  let allowLogout = false;
  const mcpReads = new Set<string>();
  const searchReads: string[] = [];
  const searchClicks: unknown[] = [];
  const searchLogId = 'a5555555-5555-4555-8555-555555555555';
  let releaseSlowSearch: (() => void) | undefined;
  let releaseCategoryDelete: (() => void) | undefined;
  const categoryDeletes: string[] = [];
  let categoryReads = 0;
  let categoryDeleted = false;
  let invitationRevoked = false;
  let releaseInvitationRevoke: (() => void) | undefined;
  const invitationWrites: string[] = [];
  const invitation = {
    id: invitationId, email: 'invitee@example.test', role: 'customer',
    expiresAt: '2028-01-01T00:00:00Z', createdAt: '2026-01-01T00:00:00Z',
    revokedAt: null, consumedAt: null, status: 'ISSUED'
  };
  const fixture = createServer(async (request, response) => {
    const json = (body: unknown, status = 200) => {
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(JSON.stringify(body));
    };
    if (request.method === 'GET' && request.url === '/api/auth/login-options') {
      if (loginMode === 'unavailable') return json({}, 503);
      return json(
        loginMode === 'fixed'
          ? { mode: 'fixed', slug: 'navigation-fixture' }
          : { mode: 'select' }
      );
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks).toString() || '{}') as {
      query?: string;
      email?: string;
      variables?: {
        id?: string;
        tenantId?: string;
        pagination?: { offset: number; limit: number };
        snapshot?: string | null;
        input?: { query?: string; limit?: number; offset?: number };
      };
    };
    if (
      request.method === 'POST' &&
      request.url === '/api/auth/session/login'
    ) {
      if (
        body.email !== email ||
        request.headers['x-tenant-slug'] !== 'navigation-fixture'
      )
        return json({}, 401);
      const exp = Math.floor(Date.now() / 1000) + 3600;
      const claims = Buffer.from(
        JSON.stringify({
          grant_type: 'direct',
          session_id: sessionId,
          tenant_id: tenantId,
          sub: actorId,
          exp
        })
      ).toString('base64url');
      const refresh = encodeRustokRefreshCredential({
        token: 'a1'.repeat(32),
        retrySeed: 'b2'.repeat(32)
      });
      response.setHeader(
        'set-cookie',
        `rustok-session=${refresh}; Path=/api/auth/session; HttpOnly; Expires=${new Date(exp * 1000).toUTCString()}`
      );
      return json({
        access_token: `fixture.${claims}.fixture`,
        expires_in: 3600,
        user: {
          id: actorId,
          email,
          name: null,
          role: 'admin',
          status: 'active',
          email_verification_required: false
        }
      });
    }
    if (request.method === 'POST' && request.url === '/api/auth/session/logout') {
      const expectedRefresh = encodeRustokRefreshCredential({
        token: 'a1'.repeat(32),
        retrySeed: 'b2'.repeat(32)
      });
      if (
        request.headers['x-rustok-expected-session-id'] !== sessionId ||
        request.headers['x-rustok-session-request'] !== '1' ||
        request.headers['x-tenant-id'] !== tenantId ||
        request.headers['x-tenant-slug'] !== 'navigation-fixture' ||
        request.headers.cookie !== `rustok-session=${expectedRefresh}`
      ) return json({ status: 'rejected' }, 409);
      logoutRequests++;
      return allowLogout ? json({ status: 'ok' }) : json({ status: 'rejected' }, 503);
    }
    if (request.url !== '/api/graphql' || request.method !== 'POST')
      return json({}, 404);
    const query = body.query ?? '';
    if (query.includes('moduleNavigation(')) {
      const prefix = Array.from(
        { length: 105 },
        (_, index) => `a_fixture_${index.toString().padStart(3, '0')}`
      );
      const slugs = [
        ...prefix,
        'auth',
        ...(brandEnabled ? ['brand'] : []),
        ...(scenario === 'category-confirmation' ? ['blog'] : []),
        'product'
      ];
      const pagination = body.variables?.pagination;
      const snapshot = `sha256:${(brandEnabled ? 'a' : 'b').repeat(64)}`;
      if (
        !pagination ||
        pagination.limit !== 100 ||
        (pagination.offset > 0 && body.variables?.snapshot !== snapshot)
      ) {
        return json({
          errors: [{ message: 'Unexpected navigation pagination' }]
        });
      }
      const enabledSlugs = slugs.slice(
        pagination.offset,
        pagination.offset + pagination.limit
      );
      return json({
        data: {
          moduleNavigation: {
            enabledSlugs,
            snapshot,
            pageInfo: {
              totalCount: slugs.length,
              hasNextPage:
                pagination.offset + enabledSlugs.length < slugs.length
            }
          }
        }
      });
    }
    if (query.includes('CurrentTenant'))
      return json({
        data: {
          currentTenant: {
            id: tenantId,
            slug: 'navigation-fixture',
            name: 'Navigation fixture'
          }
        }
      });
    if (query.includes('rbacReadAllowed'))
      return json({ data: { rbacReadAllowed: false } });
    if (query.includes('mcpAdminAvailable'))
      return json({ data: { mcpAdminAvailable: mcpAllowed } });
    if (query.includes('AdminGlobalSearch(') || query.includes('TrackSearchClick(')) {
      const claims = request.headers.authorization?.split('.')[1];
      const identity = claims ? JSON.parse(Buffer.from(claims, 'base64url').toString()) : null;
      if (identity?.session_id !== sessionId || identity?.sub !== actorId ||
          request.headers['x-tenant-id'] !== tenantId ||
          request.headers['x-tenant-slug'] !== 'navigation-fixture') {
        return json({ errors: [{ message: 'Unexpected search session scope' }] });
      }
      const input = body.variables?.input;
      if (query.includes('TrackSearchClick(')) {
        searchClicks.push(input);
        return json({ data: { trackSearchClick: { success: true, tracked: true } } });
      }
      if (!input?.query || input.limit !== 8 || input.offset !== 0) {
        return json({ errors: [{ message: 'Unexpected search input' }] });
      }
      searchReads.push(input.query);
      if (input.query === 'slow') {
        await new Promise<void>(resolve => { releaseSlowSearch = resolve; });
      }
      // Only the two search-race terms have fixture matches. Local command
      // queries still get the real full-search fallback but no invented hits.
      const matchingQuery = input.query === 'slow' || input.query === 'fresh';
      const title = input.query === 'slow' ? 'Stale search result' : 'Owner ranked brand';
      return json({
        data: { adminGlobalSearch: {
          queryLogId: input.query === 'slow' ? 'a6666666-6666-4666-8666-666666666666' : input.query === 'fresh' ? searchLogId : null,
          total: matchingQuery ? 1 : 0, tookMs: 1, engine: 'fixture',
          items: matchingQuery ? [{
            id: brandId, entityType: 'brand', sourceModule: 'brand',
            title, snippet: 'Ranked by the owner', score: 1, locale: 'en',
            url: '/dashboard/brands', payload: '{}'
          }] : []
        } }
      });
    }
    if (scenario === 'invitation-confirmation' && query.includes('query UserDirectoryAccess')) {
      return json({ data: { me: { id: actorId, list: true, create: true, manage: true } } });
    }
    if (scenario === 'invitation-confirmation' && query.includes('query Users(')) {
      return json({ data: { users: { edges: [], pageInfo: { totalCount: 0 } } } });
    }
    if (scenario === 'invitation-confirmation' && query.includes('query UserInviteLedger')) {
      const row = invitationRevoked
        ? { ...invitation, status: 'REVOKED', revokedAt: '2027-01-02T00:00:00Z' }
        : invitation;
      return json({ data: { userInviteLedger: { items: [row], nextAfter: null } } });
    }
    if (scenario === 'invitation-confirmation' && query.includes('mutation RevokeInvitation')) {
      if (body.variables?.id !== invitationId ||
          request.headers['x-tenant-id'] !== tenantId ||
          request.headers['x-tenant-slug'] !== 'navigation-fixture') {
        return json({ errors: [{ message: 'Unexpected invitation revocation scope' }] });
      }
      invitationWrites.push(body.variables.id);
      await new Promise<void>(resolve => { releaseInvitationRevoke = resolve; });
      invitationRevoked = true;
      return json({ data: { revokeUserInvite: {
        ...invitation, status: 'REVOKED', revokedAt: '2027-01-02T00:00:00Z'
      } } });
    }
    if (query.includes('query BlogCategories(')) {
      categoryReads++;
      const stamp = '2026-01-01T00:00:00Z';
      const items = categoryDeleted ? [] : [{
        id: categoryId, locale: 'en', effectiveLocale: 'en',
        name: 'Fixture Category', slug: 'fixture-category',
        description: null, parentId: null, position: 0,
        createdAt: stamp, updatedAt: stamp
      }];
      return json({ data: { blogCategories: { items, total: items.length } } });
    }
    if (query.includes('mutation DeleteBlogCategory(')) {
      if (body.variables?.id !== categoryId ||
          body.variables.tenantId !== tenantId ||
          request.headers['x-tenant-slug'] !== 'navigation-fixture') {
        return json({ errors: [{ message: 'Unexpected category deletion scope' }] });
      }
      categoryDeletes.push(body.variables.id);
      if (categoryDeletes.length === 1) {
        await new Promise<void>(resolve => { releaseCategoryDelete = resolve; });
        return json({ data: { deleteBlogCategory: false } });
      }
      categoryDeleted = true;
      return json({ data: { deleteBlogCategory: true } });
    }
    if (query.includes('ProductAdminBrands')) {
      brandReads++;
      const stamp = '2026-01-01T00:00:00Z';
      return json({
        data: {
          brands: {
            total: 1,
            page: 1,
            perPage: 20,
            items: [
              {
                id: brandId,
                tenantId,
                slug: 'fixture-brand',
                name: 'Fixture Brand',
                description: null,
                websiteUrl: null,
                logoMediaId: null,
                isActive: true,
                createdAt: stamp,
                updatedAt: stamp
              }
            ]
          }
        }
      });
    }
    for (const field of [
      'mcpModuleScaffoldDrafts',
      'mcpAuditEvents',
      'mcpClients'
    ]) {
      if (query.includes(field + '(limit:')) {
        mcpReads.add(field);
        return json({ data: { [field]: [] } });
      }
    }
    if (query.includes('AdminProfile'))
      return json({
        data: { me: { id: actorId, email, name: null, role: 'admin' } }
      });
    return json({
      errors: [{ message: 'Unexpected operation in navigation fixture' }]
    });
  });

  await new Promise<void>((resolve, reject) => {
    fixture.once('error', reject);
    fixture.listen(3266, '127.0.0.1', resolve);
  });
  try {
    await page.goto('/dashboard/brands?locale=en');
    await expect(page).toHaveURL(
      /^http:\/\/127\.0\.0\.1:3265\/auth\/sign-in\?/
    );
    await expect(page.locator('#tenant')).toBeVisible();
    if (scenario === 'login') {
      loginMode = 'unavailable';
      await page.reload();
      await expect(page.getByRole('alert').filter({ hasText: 'Sign-in settings' })).toBeVisible();
      await expect(page.locator('#tenant, #password')).toHaveCount(0);
      loginMode = 'fixed';
      await page.reload();
      await expect(page.locator('#email')).toBeVisible();
      await expect(page.locator('#tenant')).toHaveCount(0);
    } else {
      await page.locator('#tenant').fill('navigation-fixture');
    }
    await page.locator('#email').fill(email);
    await page.locator('#password').fill('local-fixture-only');
    await page.locator('button[type="submit"]').click();
    await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);

    if (scenario === 'login') return;

    const brandLink = page.locator('a[href="/dashboard/brands"]');
    const mcpLink = page.locator('a[href="/dashboard/mcp"]');
    await expect(brandLink).toBeVisible();
    await expect(mcpLink).toHaveCount(0);
    await expect(
      page.getByText('Fixture Brand', { exact: true })
    ).toBeVisible();

    const trigger = page.locator('header button[aria-haspopup="dialog"]');
    const dialog = page.getByRole('dialog', { name: 'Command palette' });
    const input = dialog.getByRole('combobox');
    const options = dialog.getByRole('option');

    if (scenario === 'invitation-confirmation') {
      await page.goto('/dashboard/users?locale=en');
      const row = page.getByRole('row').filter({ hasText: invitation.email });
      const revoke = row.getByRole('button', { name: 'Revoke', exact: true });
      await expect(revoke).toBeVisible();
      const alert = page.getByRole('alertdialog', { name: 'Revoke invitation?' });
      const cancel = alert.getByRole('button', { name: 'Cancel', exact: true });
      const confirm = alert.getByRole('button', { name: 'Revoke', exact: true });
      await revoke.click();
      await expect(cancel).toBeFocused();
      await expect(alert).toHaveAccessibleDescription(/invitee@example.test/);
      await expect(alert).not.toHaveAttribute('style', /.+/);
      await expect(alert.locator('[style]')).toHaveCount(0);
      await page.mouse.click(4, 4);
      await expect(alert).toBeVisible();
      await cancel.click();
      await expect(alert).toHaveCount(0);
      expect(invitationWrites).toEqual([]);
      await revoke.click();
      await confirm.click();
      await expect.poll(() => invitationWrites).toEqual([invitationId]);
      await expect(cancel).toBeDisabled();
      await expect(alert.getByRole('button', { name: 'Revoking…' })).toBeDisabled();
      await page.keyboard.press('Escape');
      await expect(alert).toBeVisible();
      releaseInvitationRevoke?.();
      await expect(alert).toHaveCount(0);
      await expect(row.getByText('Revoked', { exact: true }).first()).toBeVisible();
      await expect(revoke).toHaveCount(0);
      await expect(page.locator('body')).not.toHaveAttribute('style', /.+/);
      expect(invitationWrites).toEqual([invitationId]);
      return;
    }

    if (scenario === 'category-confirmation') {
      await page.goto('/dashboard/blog/categories?locale=en');
      const row = page.getByRole('row').filter({ hasText: 'Fixture Category' });
      const remove = row.getByRole('button', { name: 'Delete', exact: true });
      await expect(remove).toBeVisible();
      const alert = page.getByRole('alertdialog', { name: 'Delete Category', exact: true });
      const cancel = alert.getByRole('button', { name: 'Cancel', exact: true });
      const confirm = alert.getByRole('button', { name: 'Delete', exact: true });
      const body = page.locator('body');

      await remove.click();
      await expect(alert).toBeVisible();
      await expect(alert).toHaveAttribute('open', '');
      await expect(alert).toHaveAccessibleDescription(/Fixture Category/);
      await expect(cancel).toBeFocused();
      await expect(alert.locator('[style]')).toHaveCount(0);
      await expect(alert).not.toHaveAttribute('style', /.+/);
      await expect(body).not.toHaveAttribute('style', /.+/);
      await expect(body).toHaveCSS('overflow', 'hidden');
      // Clicking the backdrop must never confirm or dismiss an alert.
      await page.mouse.click(4, 4);
      await expect(alert).toBeVisible();
      expect(categoryDeletes).toEqual([]);
      await remove.evaluate(node => (node as HTMLElement).focus());
      await expect(remove).not.toBeFocused();
      await page.keyboard.press('Escape');
      await expect(alert).toBeHidden();
      await expect(remove).toBeFocused();
      expect(categoryDeletes).toEqual([]);
      await remove.click();
      await cancel.click();
      await expect(alert).toBeHidden();
      await expect(remove).toBeFocused();
      expect(categoryDeletes).toEqual([]);

      // Owner rejects the first delayed receipt. No duplicate submit or Escape
      // can dismiss the pending operation, and no success is invented.
      await remove.click();
      const previousReads = categoryReads;
      await confirm.click();
      await expect.poll(() => categoryDeletes).toEqual([categoryId]);
      await expect(confirm).toBeDisabled();
      await expect(cancel).toBeDisabled();
      await page.keyboard.press('Escape');
      await expect(alert).toBeVisible();
      await page.mouse.click(4, 4);
      await expect(alert).toBeVisible();
      expect(categoryDeletes).toEqual([categoryId]);
      releaseCategoryDelete?.();
      await expect(alert).toBeHidden();
      await expect(page.getByText('Failed to delete category', { exact: true })).toBeVisible();
      await expect.poll(() => categoryReads).toBeGreaterThan(previousReads);
      await expect(remove).toBeVisible();

      // Explicitly reopen only after the owner read has reconciled the row.
      await remove.click();
      await confirm.click();
      await expect(alert).toBeHidden();
      await expect(row).toHaveCount(0);
      expect(categoryDeletes).toEqual([categoryId, categoryId]);
      await expect(page.getByText('Category deleted', { exact: true })).toBeVisible();
      await expect(body).not.toHaveAttribute('style', /.+/);
      return;
    }

    if (scenario === 'sidebar-tooltip') {
      const sidebar = page.locator('[data-slot="sidebar"][data-side="left"]');
      const toggle = page.locator('[data-slot="sidebar-trigger"]');
      const platform = sidebar.getByRole('button', { name: 'Platform', exact: true });
      const tips = page.locator('[data-slot="sidebar-tooltip"]:popover-open');
      if (await sidebar.getAttribute('data-state') === 'expanded') await toggle.click();
      await expect(sidebar).toHaveAttribute('data-state', 'collapsed');
      await expect(tips).toHaveCount(0);
      await brandLink.hover();
      await expect(tips).toHaveCount(1);
      await expect(tips).toHaveText('Brands');
      await expect(tips).toBeVisible();
      await expect(tips).not.toHaveAttribute('style', /.+/);
      await expect(brandLink).not.toHaveAttribute('style', /.+/);
      const anchor = await brandLink.boundingBox();
      const label = await tips.boundingBox();
      const viewport = page.viewportSize();
      if (!anchor || !label || !viewport) throw new Error('Missing tooltip geometry');
      expect(label.x).toBeGreaterThanOrEqual(anchor.x + anchor.width);
      expect(label.x + label.width).toBeLessThanOrEqual(viewport.width);
      expect(Math.abs(label.y + label.height / 2 - anchor.y - anchor.height / 2)).toBeLessThan(8);
      // The label must be painted outside the clipped sidebar, not just have a box.
      expect(await tips.evaluate(node => {
        const bounds = node.getBoundingClientRect();
        return document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2) === node;
      })).toBe(true);
      await tips.hover();
      await expect(tips).toBeVisible();
      await page.mouse.move(viewport.width - 20, viewport.height - 20);
      await expect(tips).toHaveCount(0);

      // Keyboard focus opens the localized label, Escape dismisses it without
      // stealing focus or toggling the existing disclosure.
      await page.keyboard.press('Tab');
      await platform.focus();
      await expect(tips).toHaveText('Platform');
      await expect(platform).toBeFocused();
      await expect(platform).toHaveAttribute('aria-expanded', 'false');
      await platform.press('Escape');
      await expect(tips).toHaveCount(0);
      await expect(platform).toBeFocused();
      await expect(platform).toHaveAttribute('aria-expanded', 'false');
      await brandLink.focus();
      await expect(tips).toHaveText('Brands');
      await platform.hover();
      await expect(tips).toHaveCount(1);
      await expect(tips).toHaveText('Platform');
      await toggle.click();
      await expect(sidebar).toHaveAttribute('data-state', 'expanded');
      await expect(tips).toHaveCount(0);
      await expect(page.locator('[data-slot="sidebar-tooltip"]')).toHaveCount(0);
      return;
    }

    if (scenario === 'mobile-sidebar' || scenario === 'mobile-infobar') {
      const originalViewport = page.viewportSize();
      if (!originalViewport) throw new Error('Missing viewport');
      await page.setViewportSize({ width: 390, height: 844 });
      const toggle = page.locator('[data-slot="sidebar-trigger"]');
      await expect(toggle).toHaveAttribute('aria-haspopup', 'dialog');
      await expect(toggle).toHaveAttribute('aria-expanded', 'false');
      const body = page.locator('body');
      await expect(body).toHaveCSS('overflow', 'hidden');
      await expect(body).not.toHaveAttribute('style', /.+/);

      async function verifyNativeSheet(panel: ReturnType<Page['getByRole']>, side: 'left' | 'right') {
        await expect(panel).toBeVisible();
        await expect(panel).toHaveAttribute('open', '');
        await expect(panel).toHaveAttribute('data-side', side);
        await expect(panel).toHaveAttribute('data-mobile', 'true');
        await expect(panel).not.toHaveAttribute('style', /.+/);
        await expect(panel.locator('[style]')).toHaveCount(0);
        await expect(body).not.toHaveAttribute('style', /.+/);
        await expect(body).toHaveCSS('overflow', 'hidden');
        const bounds = await panel.boundingBox();
        if (!bounds) throw new Error('Missing native sheet bounds');
        expect(bounds.x).toBeGreaterThanOrEqual(0);
        expect(bounds.x + bounds.width).toBeLessThanOrEqual(390);
        expect(bounds.height).toBe(844);
        if (side === 'left') expect(bounds.x).toBe(0);
        else expect(bounds.x + bounds.width).toBe(390);
        const close = panel.getByRole('button', { name: 'Close panel', exact: true });
        await expect(close).toBeFocused();
        await toggle.evaluate(node => (node as HTMLElement).focus());
        await expect(close).toBeFocused();
        return close;
      }

      if (scenario === 'mobile-sidebar') {
        const panel = page.getByRole('dialog', { name: 'Navigation', exact: true });
        await toggle.click();
        let close = await verifyNativeSheet(panel, 'left');
        const controlId = await toggle.getAttribute('aria-controls');
        expect(controlId).toBeTruthy();
        await expect(panel).toHaveAttribute('id', controlId!);
        await expect(toggle).toHaveAttribute('aria-expanded', 'true');
        await expect(panel.getByText('navigation-fixture', { exact: true })).toBeVisible();
        await expect(panel.getByRole('link', { name: 'Brands', exact: true })).toBeVisible();
        await close.press('Escape');
        await expect(panel).toHaveCount(0);
        await expect(toggle).toBeFocused();
        await expect(toggle).toHaveAttribute('aria-expanded', 'false');

        await toggle.click();
        close = await verifyNativeSheet(panel, 'left');
        await close.click();
        await expect(panel).toHaveCount(0);
        await expect(toggle).toBeFocused();
        await toggle.click();
        await verifyNativeSheet(panel, 'left');
        await page.mouse.click(386, 400);
        await expect(panel).toHaveCount(0);

        // The existing session-bound account menu works inside the native
        // mobile panel; client route navigation must dismiss the panel.
        await toggle.click();
        await panel.getByRole('button', { name: 'User', exact: true }).click();
        await panel.getByRole('menuitem', { name: 'Profile', exact: true }).click();
        await expect(page).toHaveURL(/\/dashboard\/profile(?:[?]|$)/);
        await expect(panel).toHaveCount(0);
        await toggle.click();
        await panel.getByRole('link', { name: 'Brands', exact: true }).click();
        await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
        await expect(panel).toHaveCount(0);
        await expect(page.getByText('Fixture Brand', { exact: true })).toBeVisible();

        // A breakpoint transition must discard the previous mobile-open state.
        await toggle.click();
        await expect(panel).toBeVisible();
        await page.setViewportSize(originalViewport);
        await expect(panel).toHaveCount(0);
        await expect(toggle).not.toHaveAttribute('aria-haspopup', 'dialog');
        await page.setViewportSize({ width: 390, height: 844 });
        await expect(toggle).toHaveAttribute('aria-haspopup', 'dialog');
        await expect(toggle).toHaveAttribute('aria-expanded', 'false');
        await expect(panel).toHaveCount(0);
        return;
      }

      // The infobar's existing keyboard shortcut exposes its real mounted
      // default owner context, rather than an artificial modal fixture.
      const panel = page.getByRole('dialog', { name: 'Information', exact: true });
      await toggle.focus();
      await page.keyboard.press('Control+i');
      let close = await verifyNativeSheet(panel, 'right');
      await expect(panel.getByText('Operator context', { exact: true })).toBeVisible();
      await close.press('Escape');
      await expect(panel).toHaveCount(0);
      await expect(toggle).toBeFocused();
      await page.keyboard.press('Control+i');
      close = await verifyNativeSheet(panel, 'right');
      await close.click();
      await expect(panel).toHaveCount(0);
      await expect(toggle).toBeFocused();
      await page.keyboard.press('Control+i');
      await verifyNativeSheet(panel, 'right');
      await page.mouse.click(4, 400);
      await expect(panel).toHaveCount(0);
      await expect(body).not.toHaveAttribute('style', /.+/);
      await expect(body).toHaveCSS('overflow', 'hidden');
      return;
    }

    if (scenario === 'palette-modal') {
      // The host root already owns a fixed, overflow-hidden document.
      // The native dialog must leave that policy and the original styles intact.
      const body = page.locator('body');
      const originalOverflow = await body.evaluate(node => getComputedStyle(node).overflow);
      expect(originalOverflow).toBe('hidden');
      await expect(body).not.toHaveAttribute('style', /.+/);
      await trigger.click();
      await expect(dialog).toBeVisible();
      await expect(input).toBeFocused();
      await expect(trigger).toHaveAttribute('aria-expanded', 'true');
      await expect(dialog.getByRole('option').filter({ hasText: 'Brands' })).toBeVisible();
      await expect(dialog.getByRole('option').filter({ hasText: 'MCP administration' })).toHaveCount(0);
      await expect(dialog.locator('[style]')).toHaveCount(0);
      await expect(dialog).not.toHaveAttribute('style', /.+/);
      await expect(body).not.toHaveAttribute('style', /.+/);
      await expect(body).toHaveCSS('overflow', originalOverflow);
      // The modal top layer makes the background inert, even if code attempts
      // to focus the still-mounted trigger.
      await trigger.evaluate(node => (node as HTMLElement).focus());
      await expect(input).toBeFocused();
      await input.press('ArrowDown');
      const active = await input.getAttribute('aria-activedescendant');
      expect(active).toBeTruthy();
      await expect(dialog.getByRole('option', { selected: true })).toHaveAttribute('id', active!);
      await input.press('ArrowUp');
      await input.press('Escape');
      await expect(dialog).toHaveCount(0);
      await expect(trigger).toBeFocused();
      await expect(trigger).toHaveAttribute('aria-expanded', 'false');
      await expect(body).toHaveCSS('overflow', originalOverflow);
      await expect(body).not.toHaveAttribute('style', /.+/);
      await trigger.click();
      await input.press('Tab');
      const dismiss = dialog.getByRole('button', { name: 'Close command palette' });
      await expect(dismiss).toBeFocused();
      await dismiss.press('Enter');
      await expect(dialog).toHaveCount(0);
      await expect(trigger).toBeFocused();

      // Native modal also opens with the global shortcut and dismisses via
      // the backdrop, without intercepting unrelated page interactions.
      await page.keyboard.press('Control+k');
      await expect(input).toBeFocused();
      await page.mouse.click(4, 4);
      await expect(dialog).toHaveCount(0);
      await trigger.click();
      await input.fill('Set Dark Theme');
      const dark = dialog.getByRole('option', { name: 'Set Dark Theme', exact: true });
      await expect(dialog.getByRole('option', { name: /^Open Search for/ })).toBeVisible();
      await expect(dark).toBeVisible();
      await dark.click();
      await expect(page.locator('html')).toHaveClass(/\bdark\b/);
      await expect(dialog).toHaveCount(0);

      // Use a non-editable focus target to exercise the registered sequence.
      await page.evaluate(() => {
        if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
      });
      await page.keyboard.press('t');
      await page.keyboard.press('t');
      await expect(page.locator('html')).not.toHaveClass(/\bdark\b/);
      return;
    }

    if (scenario === 'palette-search') {
      // Exercise the real session-scoped gateway and retain owner-ranked
      // results even when their display title does not contain the query.
      await trigger.click();
      await input.fill('slow');
      await expect.poll(() => searchReads.includes('slow')).toBe(true);
      await input.fill('fresh');
      const ownerResult = dialog.getByRole('option', { name: 'Owner ranked brand Ranked by the owner', exact: true });
      await expect(ownerResult).toBeVisible();
      const lateResponse = page.waitForResponse(response =>
        new URL(response.url()).pathname === '/api/rustok/graphql' &&
        response.request().postData()?.includes('"slow"') === true
      );
      releaseSlowSearch?.();
      expect((await lateResponse).status()).toBe(200);
      await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
      await expect(options.filter({ hasText: 'Stale search result' })).toHaveCount(0);
      await expect(ownerResult).toBeVisible();
      await ownerResult.click();
      await expect(dialog).toHaveCount(0);
      await expect.poll(() => searchClicks).toEqual([{
        queryLogId: searchLogId, documentId: brandId, position: 1, href: '/dashboard/brands'
      }]);
      await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
      return;
    }

    if (scenario === 'palette-navigation') {
      // Actual current admission is the sole source of local commands.
      // Keyboard selection navigates to the same current owner route.
      await page.locator('header').getByRole('button', { name: 'User', exact: true }).click();
      await page.getByRole('menuitem', { name: 'Profile', exact: true }).click();
      await expect(page).toHaveURL(/\/dashboard\/profile(?:[?]|$)/);
      await trigger.click();
      await input.fill('Brands');
      const brandCommand = dialog.getByRole('option', { name: 'Brands Go to Brands', exact: true });
      await expect(brandCommand).toBeVisible();
      await expect(brandCommand).toHaveAttribute('aria-selected', 'true');
      await input.press('Enter');
      await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
      await expect(page.getByText('Fixture Brand', { exact: true })).toBeVisible();
      brandEnabled = false;
      await page.reload();
      await expect(page.getByRole('heading', { name: 'Brand module is disabled' })).toBeVisible();
      await trigger.click();
      await expect(dialog.getByRole('option').filter({ hasText: 'Go to Modules' })).toBeVisible();
      await expect(dialog.getByRole('option').filter({ hasText: 'Brands' })).toHaveCount(0);
      await input.press('Escape');
      return;
    }

    if (scenario === 'account') {
      const header = page.locator('header').getByRole('button', { name: 'User', exact: true });
      const sidebar = page.locator('[data-slot="sidebar"][data-side="left"]');
      const sidebarTrigger = sidebar.getByRole('button', { name: 'User', exact: true });
      const menu = page.getByRole('menu');
      const profile = menu.getByRole('menuitem', { name: 'Profile', exact: true });
      const logout = menu.getByRole('menuitem', { name: 'Sign out', exact: true });

      await header.focus();
      await header.press('ArrowDown');
      await expect(header).toHaveAttribute('aria-expanded', 'true');
      await expect(menu).toBeVisible();
      await expect(menu.getByText(email, { exact: true })).toBeVisible();
      await expect(profile).toBeFocused();
      const headerMenuId = await header.getAttribute('aria-controls');
      if (!headerMenuId) throw new Error('Missing header menu association');
      await expect(menu).toHaveAttribute('id', headerMenuId);
      await profile.press('ArrowDown');
      await expect(logout).toBeFocused();
      await logout.press('Home');
      await expect(profile).toBeFocused();
      await profile.press('End');
      await expect(logout).toBeFocused();
      await logout.press('Escape');
      await expect(menu).toHaveCount(0);
      await expect(header).toBeFocused();

      // Mouse interaction and light dismissal retain the regular page.
      await header.click();
      await expect(menu).toBeVisible();
      await page.getByRole('button', { name: 'Toggle theme' }).click();
      await expect(menu).toHaveCount(0);
      expect(logoutRequests).toBe(0);

      await header.click();
      await expect(profile).toBeFocused();
      await profile.press('Tab');
      await expect(menu).toHaveCount(0);
      await header.click();
      await profile.click();
      await expect(page).toHaveURL(/\/dashboard\/profile(?:[?]|$)/);
      await brandLink.click();
      await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
      await expect(page.getByText('Fixture Brand', { exact: true })).toBeVisible();

      // The compact sidebar opens in the opposite static placement and
      // reaches the real host logout endpoint without hiding a failed owner reply.
      await sidebarTrigger.focus();
      await sidebarTrigger.press('ArrowUp');
      await expect(logout).toBeFocused();
      const sidebarMenuId = await sidebarTrigger.getAttribute('aria-controls');
      if (!sidebarMenuId) throw new Error('Missing sidebar menu association');
      expect(sidebarMenuId).not.toBe(headerMenuId);
      await expect(menu).toHaveAttribute('id', sidebarMenuId);
      const panel = await menu.boundingBox();
      if (!panel) throw new Error('Account menu layout is unavailable');
      const viewport = page.viewportSize();
      if (!viewport) throw new Error('Browser viewport is unavailable');
      expect(panel.x).toBeGreaterThanOrEqual(0);
      expect(panel.y).toBeGreaterThanOrEqual(0);
      expect(panel.x + panel.width).toBeLessThanOrEqual(viewport.width);
      expect(panel.y + panel.height).toBeLessThanOrEqual(viewport.height);
      expect(await menu.locator('[style]').count()).toBe(0);
      expect(await menu.getAttribute('style')).toBeNull();
      const rejected = page.waitForResponse(response =>
        new URL(response.url()).pathname === '/api/auth/signout' &&
        response.request().method() === 'POST'
      );
      await logout.click();
      expect((await rejected).status()).toBe(503);
      await expect(page.getByText('Sign-out could not be confirmed.', { exact: false })).toBeVisible();
      await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
      expect(logoutRequests).toBe(1);
      await expect(menu).toHaveCount(0);

      // Retry from the header with the displayed lineage. A confirmed owner
      // receipt must clear both cookie sets and establish a fresh sign-in page.
      allowLogout = true;
      await header.click();
      const confirmed = page.waitForResponse(response =>
        new URL(response.url()).pathname === '/api/auth/signout' &&
        response.request().method() === 'POST'
      );
      await logout.press('Enter');
      expect((await confirmed).status()).toBe(200);
      await expect(page).toHaveURL(/\/auth\/sign-in(?:[?]|$)/);
      expect(logoutRequests).toBe(2);
      const cookies = await page.context().cookies();
      expect(cookies.filter(cookie => /^(?:__Secure-)?authjs\.session-token(?:\.\d+)?$|^rustok-(?:access|session)$/.test(cookie.name))).toEqual([]);
      return;
    }

    if (scenario === 'shell') {
      const sidebar = page.locator('[data-slot="sidebar"][data-side="left"]');
      const toggle = page.locator('[data-slot="sidebar-trigger"]');
      if (await sidebar.getAttribute('data-state') === 'collapsed') await toggle.click();
      await expect(sidebar).toHaveAttribute('data-state', 'expanded');
      const platform = sidebar.getByRole('button', { name: 'Platform', exact: true });
      const modules = sidebar.getByRole('link', { name: 'Modules', exact: true });
      await expect(platform).toHaveAttribute('aria-expanded', 'false');
      await platform.focus();
      await platform.press('Enter');
      await expect(platform).toHaveAttribute('aria-expanded', 'true');
      await expect(modules).toBeVisible();
      const controlledId = await platform.getAttribute('aria-controls');
      if (!controlledId) throw new Error('Missing disclosure ARIA association');
      const controlled = sidebar.locator('[data-slot="collapsible-content"]').filter({ has: page.getByRole('link', { name: 'Modules', exact: true }) });
      await expect(controlled).toHaveAttribute('id', controlledId);
      await expect(controlled).not.toHaveAttribute('style', /.+/);
      await platform.press('Space');
      await expect(platform).toHaveAttribute('aria-expanded', 'false');
      await expect(modules).toHaveCount(0);
      await expect(sidebar.locator('[data-slot="collapsible-content"][style]')).toHaveCount(0);
      await toggle.click();
      await expect(sidebar).toHaveAttribute('data-state', 'collapsed');

      // Shrink the real authenticated page so its contents overflow, then
      // scroll using native keyboard semantics rather than measured thumb CSS.
      await page.setViewportSize({ width: 1280, height: 220 });
      const viewport = page.locator('[data-slot="scroll-area"]');
      await expect(viewport).toHaveCount(1);
      await expect(viewport).not.toHaveAttribute('style', /.+/);
      await expect.poll(() => viewport.evaluate(node => node.scrollHeight - node.clientHeight)).toBeGreaterThan(0);
      await viewport.focus();
      await viewport.press('End');
      await expect.poll(() => viewport.evaluate(node => node.scrollTop)).toBeGreaterThan(0);
      return;
    }

    brandEnabled = false;
    const previousBrandReads = brandReads;
    await page.reload();
    await expect(
      page.getByRole('heading', { name: 'Brand module is disabled' })
    ).toBeVisible();
    await expect(brandLink).toHaveCount(0);
    expect(brandReads).toBe(previousBrandReads);

    brandEnabled = true;
    await page.reload();
    await expect(brandLink).toBeVisible();
    await expect(
      page.getByText('Fixture Brand', { exact: true })
    ).toBeVisible();

    await page.goto('/dashboard/mcp');
    await expect(
      page.getByRole('heading', { name: 'MCP administration unavailable' })
    ).toBeVisible();
    await expect(mcpLink).toHaveCount(0);
    expect(mcpReads.size).toBe(0);

    mcpAllowed = true;
    await page.reload();
    await expect(mcpLink).toBeVisible();
    await expect(
      page.getByRole('heading', { name: 'MCP administration', exact: true })
    ).toBeVisible();
    await expect.poll(() => mcpReads.size).toBe(3);

    mcpAllowed = false;
    mcpReads.clear();
    await page.reload();
    await expect(
      page.getByRole('heading', { name: 'MCP administration unavailable' })
    ).toBeVisible();
    await expect(mcpLink).toHaveCount(0);
    expect(mcpReads.size).toBe(0);

    await brandLink.click();
    await expect(page).toHaveURL(/\/dashboard\/brands(?:[?]|$)/);
    await expect(
      page.getByText('Fixture Brand', { exact: true })
    ).toBeVisible();
  } finally {
    releaseSlowSearch?.();
    releaseCategoryDelete?.();
    releaseInvitationRevoke?.();
    fixture.closeAllConnections();
    await new Promise<void>((resolve) => fixture.close(() => resolve()));
  }
}
