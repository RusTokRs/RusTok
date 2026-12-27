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

type ScheduleInput = {
  requestId: string;
  expectedRevision: string;
  enabled: boolean;
  firstDueEpoch: string;
  intervalHours: number;
  vaultId: string;
};

async function exerciseSchedule(page: Page, client: Client) {
  const data = fixture();
  const manageToken = required('RUSTOK_BACKUP_BROWSER_MANAGE_TOKEN');
  if (manageToken === data.token)
    throw new Error('Distinct Manage credential required');
  await signIn(page, client, data);
  const endpoint =
    client === 'leptos'
      ? backendOrigin + '/api/graphql'
      : nextOrigin + '/api/rustok/graphql';
  const url =
    client === 'leptos'
      ? backendOrigin + '/admin/modules/backup'
      : nextOrigin + '/dashboard/backup';
  type Operation =
    'BackupOverview' | 'BackupScheduleSettings' | 'BackupChangeSchedule';
  function operation(request: Request): Operation | null {
    if (request.url() !== endpoint || request.method() !== 'POST') return null;
    const body = request.postDataJSON() as {
      query?: string;
      operationName?: string;
    };
    for (const [name, pattern] of [
      ['BackupOverview', /^\s*query\s+BackupOverview\s*\(/],
      ['BackupScheduleSettings', /^\s*query\s+BackupScheduleSettings\s*\{/],
      ['BackupChangeSchedule', /^\s*mutation\s+BackupChangeSchedule\s*\(/]
    ] as const) {
      if (
        pattern.test(body?.query ?? '') &&
        (body.operationName === undefined || body.operationName === name)
      )
        return name;
    }
    return null;
  }
  let grant: 'none' | 'read' | 'manage' = 'none';
  let loseReply = false;
  let nativeAuth: string | undefined;
  let lostReceipt: unknown;
  const submitted: ScheduleInput[] = [];
  await page.route(endpoint, async (route) => {
    const name = operation(route.request());
    if (name === null) {
      await route.continue();
      return;
    }
    const headers = await route.request().allHeaders();
    if (client === 'leptos') nativeAuth = headers.authorization;
    const credential =
      name === 'BackupOverview'
        ? data.token
        : grant === 'manage'
          ? manageToken
          : grant === 'read'
            ? data.token
            : undefined;
    const admittedHeaders = credential
      ? { ...headers, 'x-rustok-host-token': credential }
      : headers;
    if (name === 'BackupChangeSchedule') {
      const body = route.request().postDataJSON() as {
        variables: { input: ScheduleInput };
      };
      submitted.push(body.variables.input);
      if (loseReply) {
        if (grant !== 'manage')
          throw new Error(
            'Only the admitted Manage mutation can simulate a lost reply'
          );
        loseReply = false;
        // Execute the actual mutation once through the real endpoint. The
        // browser loses only the response, never receives a simulated receipt.
        const response = await route.fetch({
          headers: admittedHeaders,
          maxRedirects: 0
        });
        expect(response.status()).toBe(200);
        const body = await response.json();
        expect(body.errors ?? []).toEqual([]);
        lostReceipt = body.data.backupChangeSchedule;
        await route.abort('failed');
        return;
      }
    }
    await route.continue({ headers: admittedHeaders });
  });

  const observe = async (name: Operation, action: () => Promise<unknown>) => {
    const [response] = await Promise.all([
      page.waitForResponse(
        (response) => operation(response.request()) === name
      ),
      action()
    ]);
    expect(response.status()).toBe(200);
    return response.json();
  };
  const heading = page.getByRole('heading', { name: 'Backups', exact: true });
  const workspace = heading.locator('xpath=ancestor::section[1]');
  const load = workspace.getByRole('button', {
    name: 'Load schedule settings',
    exact: true
  });
  const save = workspace.getByRole('button', {
    name: 'Save schedule',
    exact: true
  });
  const retry = workspace.getByRole('button', {
    name: 'Retry same request',
    exact: true
  });
  const interval = workspace.locator('#backup-schedule-interval');
  const first = workspace.locator('#backup-schedule-first');
  const enabled = workspace.locator('#backup-schedule-enabled');
  const vault = workspace.locator('#backup-schedule-vault');
  const denied = (body: {
    data?: unknown;
    errors?: Array<{ extensions?: { code?: string } }>;
  }) => {
    expect(body.data ?? null).toBeNull();
    expect(body.errors?.map((error) => error.extensions?.code)).toEqual([
      'PERMISSION_DENIED'
    ]);
  };

  await page.goto(url);
  await expect(heading).toBeVisible();
  // An authenticated tenant administrator and a Read operator can neither
  // load Manage settings nor infer authorization from the visible catalog.
  for (const authority of ['none', 'read'] as const) {
    grant = authority;
    denied(await observe('BackupScheduleSettings', () => load.click()));
    await expect(
      workspace.getByText('Host Manage authority required.', { exact: true })
    ).toBeVisible();
    await expect(save).toHaveCount(0);
    await expect(load).toBeEnabled();
  }

  const priorRevision = client === 'leptos' ? '0' : '1';
  const nextRevision = client === 'leptos' ? '1' : '2';
  const chosenVault = '00000000-0000-0000-0000-00000000000' + nextRevision;
  const due = client === 'leptos' ? '2099-01-01T09:00' : '2099-01-02T10:00';
  const hours = client === 'leptos' ? 12 : 36;
  const firstDueEpoch = String(Date.parse(due + ':00Z') / 1000);
  const targetEnabled = client === 'leptos';
  const loadManage = async () => {
    // The editor holds its lease through the automatic settings read after
    // a mutation. Do not observe a stale Read response as the next Manage read.
    await expect(load).toBeEnabled();
    grant = 'manage';
    const body = await observe('BackupScheduleSettings', () => load.click());
    expect(body.errors ?? []).toEqual([]);
    const settings = body.data.backupScheduleSettings;
    expect(settings.schedule?.revision ?? '0').toBe(priorRevision);
    expect(settings.enrolledVaultIds).toEqual([
      '00000000-0000-0000-0000-000000000001',
      '00000000-0000-0000-0000-000000000002'
    ]);
    expect(settings.captureAuthorized).toBe(false);
    expect(settings.restoreAuthorized).toBe(false);
    await expect(interval).toBeVisible();
  };
  async function edit() {
    if (client === 'leptos') {
      await enabled.setChecked(targetEnabled);
      await vault.selectOption(chosenVault);
    } else {
      const checked = (await enabled.getAttribute('aria-checked')) === 'true';
      if (checked !== targetEnabled) await enabled.click();
      await vault.click();
      await page
        .getByRole('option', { name: chosenVault, exact: true })
        .click();
    }
    await first.fill(due);
    await interval.fill(String(hours));
    await expect(save).toBeEnabled();
  }
  await loadManage();
  await edit();
  // Lose Manage after the UI has loaded its settings. The actual owner must
  // reject the change; a previously admitted client cannot grant itself write.
  grant = 'read';
  const [deniedRefresh, deniedChange] = await Promise.all([
    page
      .waitForResponse(
        (response) => operation(response.request()) === 'BackupScheduleSettings'
      )
      .then(async (response) => {
        expect(response.status()).toBe(200);
        return response.json();
      }),
    observe('BackupChangeSchedule', () => save.click())
  ]);
  denied(deniedChange);
  denied(deniedRefresh);
  await expect(load).toBeEnabled();
  await expect(
    workspace.getByText('Host Manage authority required.', { exact: true })
  ).toBeVisible();
  await expect(save).toHaveCount(0);
  await loadManage();
  await edit();

  // A committed request's response is deliberately lost. The actual form
  // must display the uncertain state and retry only the exact original input.
  loseReply = true;
  await save.click();
  await expect(workspace.getByText(/Result uncertain\./)).toBeVisible();
  await expect(retry).toBeEnabled();
  expect(loseReply).toBe(false);
  expect(submitted).toHaveLength(2);
  const original = submitted[1];
  expect(original).toMatchObject({
    expectedRevision: priorRevision,
    enabled: targetEnabled,
    firstDueEpoch,
    intervalHours: hours,
    vaultId: chosenVault
  });
  expect(original.requestId).toMatch(/^[0-9a-f-]{36}$/);
  expect(original.requestId).not.toBe(submitted[0].requestId);
  // The shared Next Apollo client inserts GraphQL type names into object
  // selections. Check the actual transport shape, including those metadata
  // fields; the direct Leptos GraphQL request does not ask for them.
  const expectedReceipt = {
    ...(client === 'next'
      ? { __typename: 'BackupScheduleReceiptPayload' }
      : {}),
    requestId: original.requestId,
    schedule: {
      ...(client === 'next'
        ? { __typename: 'BackupScheduleConfigurationPayload' }
        : {}),
      revision: nextRevision,
      enabled: targetEnabled,
      firstDueEpoch,
      intervalHours: hours,
      vaultId: chosenVault
    },
    captureAuthorized: false,
    restoreAuthorized: false
  };
  expect(lostReceipt).toEqual(expectedReceipt);
  const repeated = await observe('BackupChangeSchedule', () => retry.click());
  expect(repeated.errors ?? []).toEqual([]);
  expect(repeated.data.backupChangeSchedule).toEqual(expectedReceipt);
  expect(submitted).toHaveLength(3);
  expect(submitted[2]).toEqual(original);
  await expect(
    workspace.getByText('Schedule revision saved.', { exact: true })
  ).toBeVisible();
  await expect(retry).toHaveCount(0);
  await expect(interval).toHaveValue(String(hours));

  if (client === 'leptos') {
    // The embedded browser remains CSR. Verify the actual native server
    // functions with its admitted tenant session and the same exact request.
    if (!nativeAuth?.startsWith('Bearer '))
      throw new Error('Missing actual browser session');
    const headers = {
      authorization: nativeAuth,
      'x-tenant-slug': 'default',
      'content-type': 'application/json',
      accept: 'application/json'
    };
    const nativeSettings = backendOrigin + '/api/fn/backup/schedule-settings';
    const nativeChange = backendOrigin + '/api/fn/backup/change-schedule';
    const nativeRequest = {
      request: {
        request_id: original.requestId,
        expected_revision: original.expectedRevision,
        enabled: original.enabled,
        first_due_epoch: original.firstDueEpoch,
        interval_hours: original.intervalHours,
        vault_id: original.vaultId
      }
    };
    for (const token of [undefined, data.token]) {
      const deniedHeaders = token
        ? { ...headers, 'x-rustok-host-token': token }
        : headers;
      for (const [endpoint, payload] of [
        [nativeSettings, {}],
        [nativeChange, nativeRequest]
      ] as const) {
        const response = await page.request.post(endpoint, {
          headers: deniedHeaders,
          data: payload,
          maxRedirects: 0
        });
        expect(response.status()).toBe(200);
        expect(await response.json()).toEqual({ Err: 'Forbidden' });
      }
    }
    const manageHeaders = { ...headers, 'x-rustok-host-token': manageToken };
    const settingsResponse = await page.request.post(nativeSettings, {
      headers: manageHeaders,
      data: {},
      maxRedirects: 0
    });
    expect(settingsResponse.status()).toBe(200);
    const settings = (await settingsResponse.json()).Ok;
    expect(settings.schedule.revision).toBe(nextRevision);
    expect(settings.enrolled_vault_ids).toContain(chosenVault);
    expect(settings.capture_authorized).toBe(false);
    expect(settings.restore_authorized).toBe(false);
    const response = await page.request.post(nativeChange, {
      headers: manageHeaders,
      data: nativeRequest,
      maxRedirects: 0
    });
    expect(response.status()).toBe(200);
    expect(await response.json()).toEqual({
      Ok: {
        request_id: original.requestId,
        schedule: {
          revision: nextRevision,
          enabled: targetEnabled,
          first_due_epoch: firstDueEpoch,
          interval_hours: hours,
          vault_id: chosenVault
        },
        capture_authorized: false,
        restore_authorized: false
      }
    });
  }
  // A separate newly authorized settings read must agree with the exact
  // mutation receipt; this is not an optimistic client-only update.
  await expect(load).toBeEnabled();
  const final = await observe('BackupScheduleSettings', () => load.click());
  expect(final.errors ?? []).toEqual([]);
  expect(final.data.backupScheduleSettings.schedule).toEqual(
    expectedReceipt.schedule
  );
  await expect(load).toBeEnabled();
  grant = 'read';
  denied(await observe('BackupScheduleSettings', () => load.click()));
  await expect(
    workspace.getByText('Host Manage authority required.', { exact: true })
  ).toBeVisible();
  await expect(interval).toHaveCount(0);
  await expect(load).toBeEnabled();
}

// These two cases follow the untouched catalog checks: first initialize on
// Leptos, then edit and disable on Next. The CI ledger asserts exactly two
// revisions across both and the native replay, with no firing or publication.
test('embedded Leptos manages one schedule revision and exact lost-response replay', async ({
  page
}) => {
  await exerciseSchedule(page, 'leptos');
});
test('external Next edits and disables the same schedule with exact lost-response replay', async ({
  page
}) => {
  await exerciseSchedule(page, 'next');
});
