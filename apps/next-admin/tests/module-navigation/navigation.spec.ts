import { createServer } from 'node:http';
import { expect, test, type Page } from '@playwright/test';
import { encodeRustokRefreshCredential } from '../../src/shared/api/auth-session';

const tenantId = 'a1111111-1111-4111-8111-111111111111';
const sessionId = 'a2222222-2222-4222-8222-222222222222';
const actorId = 'a3333333-3333-4333-8333-333333333333';
const email = 'admin@example.test';
const brandId = 'a4444444-4444-4444-8444-444444444444';

test('login only asks for a tenant when selection is enabled', async ({
  page
}) => {
  await runWithFixture(page, 'login');
});

test('admission and owner navigation follow the current module policy and MCP permission', async ({
  page
}) => {
  await runWithFixture(page, 'navigation');
});

async function runWithFixture(page: Page, scenario: 'login' | 'navigation') {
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
      await expect(page.getByRole('alert')).toContainText('Sign-in settings');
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
