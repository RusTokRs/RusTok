import { readFileSync } from 'node:fs';
import { expect, test, type Page, type Request } from '@playwright/test';

const backendOrigin = 'http://127.0.0.1:5150';
const nextOrigin = 'http://127.0.0.1:3517';

type RecordFacts = {
  archive_sha256: string;
  archive_bytes: number;
  format_version: number;
  postgres_major: number;
  module_count: number;
  object_count: number;
};

type CatalogRecord = { facts: RecordFacts; registered_at: string };

function required(name: string) {
  const value = process.env[name];
  if (!value?.trim())
    throw new Error('Missing disposable fixture setting ' + name);
  return value;
}

function fixture() {
  if (
    required('RUSTOK_BACKUP_BROWSER_DISPOSABLE') !== '1' ||
    required('SUPERADMIN_EMAIL') !== 'browser-smoke@example.invalid'
  ) {
    throw new Error('Refusing non-fixture credentials');
  }
  const catalog = JSON.parse(
    readFileSync(required('RUSTOK_BACKUP_BROWSER_EXPECTED'), 'utf8')
  ) as { records: CatalogRecord[]; next_after: string | null };
  if (catalog.records.length !== 26 || catalog.next_after !== null) {
    throw new Error('Expected the exact fixture catalog');
  }
  return {
    email: required('SUPERADMIN_EMAIL'),
    password: required('SUPERADMIN_PASSWORD'),
    token: required('RUSTOK_BACKUP_BROWSER_HOST_TOKEN'),
    records: catalog.records
  };
}

type Client = 'leptos' | 'next';

async function signIn(
  page: Page,
  client: Client,
  credentials: ReturnType<typeof fixture>
) {
  if (client === 'leptos') {
    // This Core fixture resolves the tenant through ingress headers and has
    // fallback disabled, including for the initial embedded Admin document.
    // Match the reviewed Core Admin authentication browser profile.
    await page.setExtraHTTPHeaders({ 'x-tenant-slug': 'default' });
    const document = await page.goto(backendOrigin + '/admin/login');
    expect(document?.status(), 'Routed Admin login document').toBe(200);
    await expect(
      page.getByRole('heading', { name: 'Sign in to admin' })
    ).toBeVisible();
    await page.locator('#signin-tenant').fill('default');
    await page.locator('#signin-email').fill(credentials.email);
    await page.locator('#signin-password').fill(credentials.password);
    await page.locator('form button[type=submit]').click();
    await expect(page).toHaveURL(/\/admin\/dashboard(?:[/?#]|$)/);
  } else {
    await page.goto(nextOrigin + '/auth/sign-in?locale=en');
    await expect(page.locator('#email')).toBeVisible();
    const tenant = page.locator('#tenant');
    if (await tenant.isVisible()) await tenant.fill('default');
    await page.locator('#email').fill(credentials.email);
    await page.locator('#password').fill(credentials.password);
    await page.locator('button[type="submit"]').click();
    await expect(page).toHaveURL(/\/dashboard(?:[/?#]|$)/);
  }
}

function expectedCells(record: CatalogRecord) {
  const { facts, registered_at } = record;
  return [
    facts.archive_sha256,
    registered_at,
    String(facts.archive_bytes),
    String(facts.format_version),
    String(facts.postgres_major),
    String(facts.module_count),
    String(facts.object_count)
  ];
}

async function exercise(page: Page, client: Client) {
  const data = fixture();
  await signIn(page, client, data);

  const endpoint =
    client === 'leptos'
      ? backendOrigin + '/api/graphql'
      : nextOrigin + '/api/rustok/graphql';
  const workspaceUrl =
    client === 'leptos'
      ? backendOrigin + '/admin/modules/backup'
      : nextOrigin + '/dashboard/backup';
  const isCatalogRequest = (request: Request) => {
    if (request.url() !== endpoint || request.method() !== 'POST') return false;
    const body = request.postDataJSON() as {
      query?: string;
      operationName?: string;
    } | null;
    return (
      /^\s*query\s+BackupOverview\s*\(/.test(body?.query ?? '') &&
      (body?.operationName === undefined ||
        body.operationName === 'BackupOverview')
    );
  };

  // This models verified operator ingress only in the CI harness. The actual
  // browser, page, transport, middleware, owner and control database run
  // unchanged. No response is stubbed, and no token is persisted in the client.
  let grant = false;
  let nativeAuth: string | undefined;
  await page.route(endpoint, async (route) => {
    if (!isCatalogRequest(route.request())) {
      await route.continue();
      return;
    }
    const headers = await route.request().allHeaders();
    if (client === 'leptos') nativeAuth = headers.authorization;
    if (!grant) {
      await route.continue();
      return;
    }
    await route.continue({
      headers: { ...headers, 'x-rustok-host-token': data.token }
    });
  });

  const observeCatalogRequest = async (action: () => Promise<unknown>) => {
    const [response] = await Promise.all([
      page.waitForResponse((response) => isCatalogRequest(response.request())),
      action()
    ]);
    expect(response.status(), 'Actual catalog endpoint response').toBe(200);
  };
  const heading = page.getByRole('heading', { name: 'Backups', exact: true });
  const workspace = heading.locator('xpath=ancestor::section[1]');
  const table = workspace.locator('table');
  const refresh = workspace.getByRole('button', {
    name: 'Refresh',
    exact: true
  });
  const previous = workspace.getByRole('button', {
    name: client === 'leptos' ? 'Previous' : 'Go to previous page',
    exact: true
  });
  const next = workspace.getByRole('button', {
    name: client === 'leptos' ? 'Next' : 'Go to next page',
    exact: true
  });

  const verifyPage = async (records: CatalogRecord[]) => {
    await expect(table).toBeVisible();
    const rows = table.locator('tbody tr');
    await expect(rows).toHaveCount(records.length);
    for (const [index, record] of records.entries()) {
      await expect(rows.nth(index).locator('td')).toHaveText(
        expectedCells(record)
      );
    }
  };

  await observeCatalogRequest(() => page.goto(workspaceUrl));
  await expect(heading).toBeVisible();
  await expect(
    workspace.getByText('Host operator authority required.', { exact: true })
  ).toBeVisible();
  await expect(table).toHaveCount(0);

  grant = true;
  await observeCatalogRequest(() => refresh.click());
  await verifyPage(data.records.slice(0, 25));
  await expect(
    workspace.getByText('Not configured', { exact: true })
  ).toBeVisible();
  await expect(previous).toBeDisabled();
  await expect(next).toBeEnabled();

  await observeCatalogRequest(() => next.click());
  await verifyPage(data.records.slice(25));
  await expect(next).toBeDisabled();
  await expect(previous).toBeEnabled();

  await observeCatalogRequest(() => previous.click());
  await verifyPage(data.records.slice(0, 25));

  // The same still-authenticated administrator loses the independent
  // ingress credential. A fresh denial must discard previously loaded rows.
  grant = false;
  await observeCatalogRequest(() => refresh.click());
  await expect(
    workspace.getByText('Host operator authority required.', { exact: true })
  ).toBeVisible();
  await expect(table).toHaveCount(0);

  if (client === 'leptos') {
    // The reviewed Core embedded build uses CSR, not hydration. Exercise the
    // mounted native endpoint explicitly with the same admitted browser
    // session, without relabeling the CSR test as a hydration browser test.
    if (!nativeAuth?.startsWith('Bearer ')) {
      throw new Error(
        'The actual Leptos session did not send its bearer credential'
      );
    }
    const headers = {
      authorization: nativeAuth,
      'x-tenant-slug': 'default',
      'content-type': 'application/json',
      accept: 'application/json'
    };
    const native = backendOrigin + '/api/fn/backup/overview';
    const request = { request: { after: null, limit: 25 } };
    const denied = await page.request.post(native, {
      headers,
      data: request,
      maxRedirects: 0
    });
    expect(denied.status(), 'Mounted native read denial response').toBe(200);
    expect(await denied.json()).toEqual({ Err: 'Forbidden' });
    const allowed = await page.request.post(native, {
      headers: { ...headers, 'x-rustok-host-token': data.token },
      data: request,
      maxRedirects: 0
    });
    expect(allowed.status(), 'Mounted native read reply').toBe(200);
    const body = await allowed.json();
    expect(
      body.Ok?.records.map(
        (record: { archive_sha256: string }) => record.archive_sha256
      )
    ).toEqual(
      data.records.slice(0, 25).map((record) => record.facts.archive_sha256)
    );
    expect(body.Ok?.next_after).toBe(data.records[24].facts.archive_sha256);
    expect(body.Ok?.capture_authorized).toBe(false);
    expect(body.Ok?.restore_authorized).toBe(false);
  }
}

test('embedded Leptos CSR Backup catalog and mounted native read use host authority and exact cursor pages', async ({
  page
}) => {
  await exercise(page, 'leptos');
});

test('external Next Backup catalog uses the shared gateway and exact cursor pages', async ({
  page
}) => {
  await exercise(page, 'next');
});
