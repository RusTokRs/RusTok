import { execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { promisify } from 'node:util';
import { expect, test } from '@playwright/test';

const operatorPath = '/api/operator/tenants';
const runProcess = promisify(execFile);
type Company = { id: string; slug: string; is_active: boolean };
type ProvisionedCompany = { tenant: Company; admin_id: string };
type Session = {
  access_token: string;
  refresh_token: string;
  user: { id: string };
};

function loopbackOrigin(value: string | undefined): string {
  const url = value && new URL(value);
  if (
    !url ||
    url.protocol !== 'http:' ||
    url.hostname !== '127.0.0.1' ||
    url.username ||
    url.password ||
    url.href !== `${url.origin}/`
  ) {
    throw new Error('Use a direct loopback Rust host origin for this fixture');
  }
  return url.origin;
}

// Do not carry the default single-tenant assertion into this two-company fixture
// or keep traces that may include its temporary credentials.
test.use({
  extraHTTPHeaders: {},
  trace: 'off',
  screenshot: 'off',
  video: 'off'
});

test('one installation keeps company identities and sessions separate', async ({
  request,
  baseURL
}) => {
  test.skip(
    process.env.RUSTOK_BROWSER_MUTATIONS !== '1' ||
      process.env.RUSTOK_BROWSER_MULTI_TENANT !== '1',
    'Requires an explicitly opted-in disposable multi-tenant host and database.'
  );
  test.setTimeout(300_000);
  const origin = loopbackOrigin(baseURL);
  const replicaURL = process.env.RUSTOK_BROWSER_REPLICA_URL;
  const replica =
    replicaURL === undefined ? undefined : loopbackOrigin(replicaURL);
  if (replica === origin)
    throw new Error('Replica must use a different loopback port');
  const redisContainer = process.env.RUSTOK_BROWSER_REPLICA_REDIS_CONTAINER;
  if (
    redisContainer !== undefined &&
    (!replica || !/^[a-f0-9]{64}$/.test(redisContainer))
  ) {
    throw new Error(
      'Redis outage requires a second host and a dedicated disposable container'
    );
  }
  const hosts = replica ? [origin, replica] : [origin];
  const observer = replica ?? origin;
  const operatorToken = process.env.RUSTOK_BROWSER_HOST_OPERATOR_TOKEN;
  if (!operatorToken?.trim())
    throw new Error('A dedicated fixture operator credential is required');

  const operator = {
    headers: { 'x-rustok-host-token': operatorToken },
    maxRedirects: 0
  } as const;
  const metrics = async (host: string) => {
    const response = await request.get(`${host}/metrics`, operator);
    expect(response.status(), 'Read cache counters with host authority').toBe(
      200
    );
    const body = await response.text();
    return (name: string) => {
      const sample = body
        .split('\n')
        .find((line) => line.startsWith(`${name} `));
      if (!sample) throw new Error(`Missing metric: ${name}`);
      return Number(sample.slice(name.length + 1));
    };
  };
  const listenerStatus = async (host: string) => {
    const response = await request.get(`${host}/health/ready`, operator);
    const { checks } = (await response.json()) as {
      checks: { name: string; status: string }[];
    };
    return [
      response.status(),
      checks.find(({ name }) => name === 'tenant_cache_invalidation')?.status
    ];
  };
  if (replica) {
    await test.step('both replicas have Redis and a ready invalidation listener', async () => {
      await Promise.all(
        hosts.map(async (host) => {
          await expect
            .poll(() => listenerStatus(host), {
              timeout: 30_000,
              message: `Tenant invalidation readiness at ${host}`
            })
            .toEqual([200, 'ok']);
          const readMetric = await metrics(host);
          expect(readMetric('rustok_cache_redis_configured')).toBe(1);
          expect(readMetric('rustok_cache_redis_healthy')).toBe(1);
        })
      );
    });
  }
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
        admin: {
          email,
          name: `Fixture Admin ${name}`,
          password,
          email_verified: true
        }
      }
    });
    expect(response.status(), `Provision company ${name}`).toBe(201);
    const company = (await response.json()) as ProvisionedCompany;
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
      ...(session ? { authorization: `Bearer ${session.access_token}` } : {})
    }
  });
  const login = async (
    company: Awaited<ReturnType<typeof createCompany>>,
    host = origin
  ) => {
    const response = await request.post(`${host}/api/auth/login`, {
      ...tenantRequest(company.tenant),
      data: { email, password: company.password }
    });
    expect(response.status(), 'Log in to the provisioned company').toBe(200);
    const session = (await response.json()) as Session;
    expect(session.user.id).toBe(company.admin_id);
    return session;
  };
  const sessionA = await login(a);
  const sessionB = await login(b);
  const me = (company: Company, session: Session, host = origin) =>
    request.get(`${host}/api/auth/me`, tenantRequest(company, session));
  const changeActivity = async (is_active: boolean) => {
    const response = await request.put(
      `${origin}${operatorPath}/${a.tenant.id}/active`,
      {
        ...operator,
        data: { is_active }
      }
    );
    expect(response.status()).toBe(200);
    expect(((await response.json()) as Company).is_active).toBe(is_active);
  };
  const routeStatus = async (host: string, company: Company) => {
    const response = await request.get(
      `${host}/api/users`,
      tenantRequest(company)
    );
    return response.status() === 403
      ? ((await response.json()) as { code: string }).code
      : response.status();
  };

  await test.step('each administrator lists only their own company identity', async () => {
    for (const [company, session] of [
      [a, sessionA],
      [b, sessionB]
    ] as const) {
      const response = await request.get(
        '/api/users',
        tenantRequest(company.tenant, session)
      );
      expect(response.status()).toBe(200);
      const { users, total } = (await response.json()) as {
        users: { id: string }[];
        total: number;
      };
      expect(total).toBe(1);
      expect(users.map(({ id }) => id)).toEqual([company.admin_id]);
    }
    const tenantAdminAtOperatorApi = await request.get(
      operatorPath,
      tenantRequest(a.tenant, sessionA)
    );
    expect(
      tenantAdminAtOperatorApi.status(),
      'Tenant authority is not host authority'
    ).toBe(403);
  });

  await test.step('revoking one session does not change the other company', async () => {
    const result = await request.post('/api/auth/logout', {
      ...tenantRequest(a.tenant),
      data: { refresh_token: sessionA.refresh_token }
    });
    expect(result.status()).toBe(200);
    expect((await me(a.tenant, sessionA)).status()).toBe(401);
    const other = await me(b.tenant, sessionB);
    expect(other.status()).toBe(200);
    expect((await other.json()).id).toBe(b.admin_id);
  });

  await test.step('suspending one company does not interrupt the other', async () => {
    const freshA = await login(a);
    const expectCompanyB = async () => {
      for (const host of hosts) {
        const response = await me(b.tenant, sessionB, host);
        expect(response.status(), `Company B remains usable at ${host}`).toBe(
          200
        );
        expect((await response.json()).id).toBe(b.admin_id);
      }
    };
    const disabledA = async (host: string) => {
      const response = await me(a.tenant, freshA, host);
      return response.status() === 403
        ? ((await response.json()) as { code: string }).code
        : response.status();
    };
    if (replica) {
      const hits = (await metrics(replica))('rustok_tenant_cache_hits');
      await expect
        .poll(
          async () => {
            const response = await me(a.tenant, freshA, replica);
            expect(
              response.status(),
              'Company A is active on the other replica'
            ).toBe(200);
            expect((await response.json()).id).toBe(a.admin_id);
            return (await metrics(replica))('rustok_tenant_cache_hits');
          },
          {
            message:
              'The other replica serves company A from the positive cache'
          }
        )
        .toBeGreaterThan(hits);
    }
    await changeActivity(false);
    try {
      await Promise.all(
        hosts.map((host) =>
          expect
            .poll(() => disabledA(host), {
              timeout: 30_000,
              message: `Tenant routing at ${host} observes the suspension`
            })
            .toBe('tenant_disabled')
        )
      );
      await expectCompanyB();
      if (replica) {
        const hits = (await metrics(replica))(
          'rustok_tenant_cache_negative_hits'
        );
        await expect
          .poll(
            async () => {
              expect(await disabledA(replica)).toBe('tenant_disabled');
              return (await metrics(replica))(
                'rustok_tenant_cache_negative_hits'
              );
            },
            {
              message:
                'The other replica serves company A from the negative cache'
            }
          )
          .toBeGreaterThan(hits);
      }
    } finally {
      await changeActivity(true);
    }
    await Promise.all(
      hosts.map((host) =>
        expect
          .poll(
            async () =>
              (
                await request.get(`${host}/api/users`, tenantRequest(a.tenant))
              ).status(),
            {
              timeout: 30_000,
              message: `Tenant routing at ${host} observes reactivation`
            }
          )
          .toBe(401)
      )
    );
    await login(a, observer);
    await expectCompanyB();
  });

  if (replica && redisContainer) {
    await test.step('a disconnected Redis listener bypasses stale routing and recovers', async () => {
      const redis = async (...args: string[]) => {
        const { stdout } = await runProcess(
          'docker',
          ['exec', redisContainer, 'redis-cli', '--raw', ...args],
          { timeout: 5_000 }
        );
        return stdout.trim();
      };
      const hits = (await metrics(replica))('rustok_tenant_cache_hits');
      await expect
        .poll(
          async () => {
            expect(await routeStatus(replica, a.tenant)).toBe(401);
            return (await metrics(replica))('rustok_tenant_cache_hits');
          },
          { message: 'Warm the replica cache before disconnecting Redis' }
        )
        .toBeGreaterThan(hits);

      try {
        expect(
          await redis('ACL', 'SETUSER', 'tenant_smoke_replica', 'off')
        ).toBe('OK');
        expect(
          Number(await redis('CLIENT', 'KILL', 'USER', 'tenant_smoke_replica'))
        ).toBeGreaterThan(0);
        await expect
          .poll(async () => (await listenerStatus(replica))[1], {
            timeout: 30_000,
            message: 'Replica detected loss of its Redis listener'
          })
          .toBe('degraded');
        expect(await listenerStatus(origin)).toEqual([200, 'ok']);

        await changeActivity(false);
        await expect
          .poll(() => routeStatus(origin, a.tenant), {
            timeout: 30_000,
            message:
              'Primary applied the suspension while replica was disconnected'
          })
          .toBe('tenant_disabled');
        expect(await routeStatus(replica, a.tenant)).toBe('tenant_disabled');
        expect(await routeStatus(replica, b.tenant)).toBe(401);
        expect((await me(b.tenant, sessionB)).status()).toBe(200);

        expect(
          await redis('ACL', 'SETUSER', 'tenant_smoke_replica', 'on')
        ).toBe('OK');
        await expect
          .poll(() => listenerStatus(replica), {
            timeout: 45_000,
            message: 'Replica reconciles the missed generation after reconnect'
          })
          .toEqual([200, 'ok']);
        const negativeHits = (await metrics(replica))(
          'rustok_tenant_cache_negative_hits'
        );
        await expect
          .poll(
            async () => {
              expect(await routeStatus(replica, a.tenant)).toBe(
                'tenant_disabled'
              );
              return (await metrics(replica))(
                'rustok_tenant_cache_negative_hits'
              );
            },
            { message: 'Recovered replica caches the current disabled state' }
          )
          .toBeGreaterThan(negativeHits);
      } finally {
        expect(
          await redis('ACL', 'SETUSER', 'tenant_smoke_replica', 'on')
        ).toBe('OK');
        await changeActivity(true);
      }
      await expect
        .poll(() => routeStatus(replica, a.tenant), {
          timeout: 30_000,
          message: 'Recovered replica observes reactivation'
        })
        .toBe(401);
      await login(a, replica);
      expect((await me(b.tenant, sessionB, replica)).status()).toBe(200);
    });
  }
});
