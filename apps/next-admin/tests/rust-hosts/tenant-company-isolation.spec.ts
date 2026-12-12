import { randomUUID } from 'node:crypto';
import { expect, test } from '@playwright/test';

const operatorPath = '/api/operator/tenants';
type Company = { id: string; slug: string; is_active: boolean };
type ProvisionedCompany = { tenant: Company; admin_id: string };
type Session = { access_token: string; refresh_token: string; user: { id: string } };

// Do not carry the default single-tenant assertion into this two-company fixture
// or keep traces that may include its temporary credentials.
test.use({ extraHTTPHeaders: {}, trace: 'off', screenshot: 'off', video: 'off' });

test('one installation keeps company identities and sessions separate', async ({ request, baseURL }) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1' || process.env.RUSTOK_BROWSER_MULTI_TENANT !== '1',
    'Requires an explicitly opted-in disposable multi-tenant host and database.',
  );
  test.setTimeout(150_000);
  const origin = baseURL && new URL(baseURL);
  if (!origin || origin.protocol !== 'http:' || origin.hostname !== '127.0.0.1' || origin.username || origin.password) {
    throw new Error('Use a direct loopback Rust host for this fixture');
  }
  const operatorToken = process.env.RUSTOK_BROWSER_HOST_OPERATOR_TOKEN;
  if (!operatorToken?.trim()) throw new Error('A dedicated fixture operator credential is required');

  const operator = { headers: { 'x-rustok-host-token': operatorToken }, maxRedirects: 0 } as const;
  const run = randomUUID();
  const email = `admin-${run}@example.invalid`;
  const createCompany = async (name: string) => {
    const slug = `company-${name.toLowerCase()}-${run}`;
    const password = `Fixture-${randomUUID()}-9!`;
    const response = await request.post(operatorPath, {
      ...operator,
      data: {
        slug,
        name: `Tenant Isolation ${name}`,
        admin: { email, name: `Fixture Admin ${name}`, password, email_verified: true },
      },
    });
    expect(response.status(), `Provision company ${name}`).toBe(201);
    const company = await response.json() as ProvisionedCompany;
    expect(company.tenant.slug).toBe(slug);
    expect(company.tenant.is_active).toBe(true);
    return { ...company, password };
  };
  const a = await createCompany('A');
  const b = await createCompany('B');
  expect(a.tenant.id).not.toBe(b.tenant.id);
  expect(a.admin_id).not.toBe(b.admin_id);

  const tenantRequest = (company: Company, session?: Session) => ({
    maxRedirects: 0,
    headers: {
      // Local hosts may select by ID; the GitHub Actions smoke host selects by slug.
      'x-tenant-id': company.id,
      'x-tenant-slug': company.slug,
      ...(session ? { authorization: `Bearer ${session.access_token}` } : {}),
    },
  });
  const login = async (company: Awaited<ReturnType<typeof createCompany>>) => {
    const response = await request.post('/api/auth/login', {
      ...tenantRequest(company.tenant),
      data: { email, password: company.password },
    });
    expect(response.status(), 'Log in to the provisioned company').toBe(200);
    const session = await response.json() as Session;
    expect(session.user.id).toBe(company.admin_id);
    return session;
  };
  const sessionA = await login(a);
  const sessionB = await login(b);
  const me = (company: Company, session: Session) =>
    request.get('/api/auth/me', tenantRequest(company, session));

  await test.step('each administrator lists only their own company identity', async () => {
    for (const [company, session] of [[a, sessionA], [b, sessionB]] as const) {
      const response = await request.get('/api/users', tenantRequest(company.tenant, session));
      expect(response.status()).toBe(200);
      const { users, total } = await response.json() as { users: { id: string }[]; total: number };
      expect(total).toBe(1);
      expect(users.map(({ id }) => id)).toEqual([company.admin_id]);
    }
    const tenantAdminAtOperatorApi = await request.get(operatorPath, tenantRequest(a.tenant, sessionA));
    expect(tenantAdminAtOperatorApi.status(), 'Tenant authority is not host authority').toBe(403);
  });

  await test.step('revoking one session does not change the other company', async () => {
    const result = await request.post('/api/auth/logout', {
      ...tenantRequest(a.tenant),
      data: { refresh_token: sessionA.refresh_token },
    });
    expect(result.status()).toBe(200);
    expect((await me(a.tenant, sessionA)).status()).toBe(401);
    const other = await me(b.tenant, sessionB);
    expect(other.status()).toBe(200);
    expect((await other.json()).id).toBe(b.admin_id);
  });

  await test.step('suspending one company does not interrupt the other', async () => {
    const freshA = await login(a);
    const changeActivity = async (is_active: boolean) => {
      const response = await request.put(`${operatorPath}/${a.tenant.id}/active`, {
        ...operator,
        data: { is_active },
      });
      expect(response.status()).toBe(200);
      expect((await response.json() as Company).is_active).toBe(is_active);
    };
    await changeActivity(false);
    try {
      await expect.poll(
        async () => (await me(a.tenant, freshA)).status(),
        { timeout: 30_000, message: 'The serving host observes the suspension' },
      ).toBe(403);
      expect((await me(b.tenant, sessionB)).status()).toBe(200);
    } finally {
      await changeActivity(true);
    }
    await expect.poll(
      async () => (await request.get('/api/users', tenantRequest(a.tenant))).status(),
      { timeout: 30_000, message: 'The serving host observes reactivation' },
    ).toBe(401);
    await login(a);
    expect((await me(b.tenant, sessionB)).status()).toBe(200);
  });
});
