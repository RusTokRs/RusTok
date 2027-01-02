import { createServer } from 'node:http';
import { expect, test, type Page } from '@playwright/test';
import { encodeRustokRefreshCredential } from '../../src/shared/api/auth-session';

const tenantId = 'a1111111-1111-4111-8111-111111111111';
const sessionId = 'a2222222-2222-4222-8222-222222222222';
const actorId = 'a3333333-3333-4333-8333-333333333333';
const email = 'admin@example.test';
const brandId = 'a4444444-4444-4444-8444-444444444444';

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

async function runWithFixture(page: Page, scenario: 'login' | 'navigation' | 'shell') {
  let loginMode: 'select' | 'fixed' | 'unavailable' = 'select';
  let brandEnabled = true;
  let mcpAllowed = false;
  let brandReads = 0;
  const mcpReads = new Set<string>();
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
        pagination?: { offset: number; limit: number };
        snapshot?: string | null;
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
    fixture.closeAllConnections();
    await new Promise<void>((resolve) => fixture.close(() => resolve()));
  }
}
