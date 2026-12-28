import {
  expect,
  test as baseTest,
  type BrowserContext,
  type Page
} from '@playwright/test';
import {
  ADMIN_GRAPHQL_DISPATCH_HEADER,
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  RUSTOK_ACCESS_COOKIE_NAME,
  RUSTOK_SESSION_COOKIE_NAME,
  isCanonicalSessionId
} from '../../src/shared/api/auth-session';
import {
  AUTH_E2E_ADMIN_PORT,
  startSessionFaultProxy
} from './session-fault-proxy';

function requiredEnvironment(name: string): string {
  const value = process.env[name];
  if (!value?.trim())
    throw new Error('Set ' + name + ' for the disposable auth test account');
  return value;
}

async function currentIdentity(page: Page) {
  return page.evaluate(async () => {
    const response = await fetch('/api/auth/session', { cache: 'no-store' });
    if (!response.ok)
      throw new Error('Auth.js session did not respond successfully');
    const session = await response.json();
    return session?.user
      ? {
          subject: session.user.id as string,
          lineage: session.user.rustokSessionId as string
        }
      : null;
  });
}

async function readAuthenticatedUser(page: Page, lineage: string) {
  return page.evaluate(async (sessionId) => {
    const response = await fetch('/api/rustok/graphql', {
      method: 'POST',
      credentials: 'same-origin',
      cache: 'no-store',
      headers: {
        'content-type': 'application/json',
        'x-rustok-expected-session-id': sessionId
      },
      body: JSON.stringify({ query: 'query AuthSessionProbe { me { id } }' })
    });
    const body = await response.json();
    return {
      status: response.status,
      subject: body.data?.me?.id as string | undefined,
      errorCount: body.errors?.length ?? 0
    };
  }, lineage);
}

const AUTH_JS_SESSION_COOKIE =
  /^(?:__Secure-)?authjs\.session-token(?:\.\d+)?$/;
const AUTH_COOKIE_NAMES = [
  RUSTOK_ACCESS_COOKIE_NAME,
  RUSTOK_SESSION_COOKIE_NAME
].sort();

async function browserAuthCookies(context: BrowserContext) {
  return (await context.cookies())
    .filter(({ name }) => AUTH_COOKIE_NAMES.includes(name))
    .sort((left, right) => left.name.localeCompare(right.name));
}

async function selectTenantIfRequired(page: Page) {
  await expect(page.locator('#email')).toBeVisible();
  const selector = page.locator('#tenant');
  if (await selector.isVisible())
    await selector.fill(requiredEnvironment('RUSTOK_AUTH_E2E_TENANT'));
}

async function submitSignIn(page: Page) {
  const email = requiredEnvironment('RUSTOK_AUTH_E2E_EMAIL');
  const password = requiredEnvironment('RUSTOK_AUTH_E2E_PASSWORD');
  await selectTenantIfRequired(page);
  await page.locator('#email').fill(email);
  await page.locator('#password').fill(password);
  await page.locator('button[type="submit"]').click();
  return email.trim().toLowerCase();
}

async function signIn(page: Page) {
  await page.goto('/auth/sign-in?locale=en');
  const email = await submitSignIn(page);
  await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/);
  return email;
}

type LogoutReceiptObservation = {
  httpStatus: number;
  status: 'ok' | 'rejected' | 'invalid';
  code: 'SESSION_REVOCATION_UNCONFIRMED' | 'other' | null;
};

type LogoutObservation = {
  httpStatus: number;
  body: Pick<LogoutReceiptObservation, 'status' | 'code'>;
  setCookieCount: number;
  expiredNames: string[];
};

let logoutObservationSerial = 0;

// Read the real browser receipt before the UI can navigate away and release
// its response body from the protocol. The clone and bounded observation do
// not replace, modify or mock the response returned to the sign-out client.
async function prepareLogoutReceiptObservation(page: Page) {
  let observed: LogoutReceiptObservation | undefined;
  const binding = '__rustokLogoutReceipt' + ++logoutObservationSerial;
  await page.exposeFunction(binding, (receipt: LogoutReceiptObservation) => {
    observed = receipt;
  });
  await page.evaluate((binding) => {
    const originalFetch = window.fetch;
    window.fetch = async (...args: Parameters<typeof fetch>) => {
      const [input, init] = args;
      const url = new URL(
        input instanceof Request ? input.url : String(input),
        window.location.href
      );
      const method = (
        init?.method ?? (input instanceof Request ? input.method : 'GET')
      ).toUpperCase();
      const response = await originalFetch.apply(window, args);
      if (
        url.origin === window.location.origin &&
        url.pathname === '/api/auth/signout' &&
        method === 'POST'
      ) {
        window.fetch = originalFetch;
        let payload: unknown;
        try {
          payload = await response.clone().json();
        } catch {
          payload = null;
        }
        const value: Record<string, unknown> =
          payload && typeof payload === 'object'
            ? (payload as Record<string, unknown>)
            : {};
        const receipt: LogoutReceiptObservation = {
          httpStatus: response.status,
          status:
            value.status === 'ok' || value.status === 'rejected'
              ? value.status
              : 'invalid',
          code:
            value.code === 'SESSION_REVOCATION_UNCONFIRMED'
              ? value.code
              : value.code === undefined
                ? null
                : 'other'
        };
        const observe = (
          window as unknown as Record<
            string,
            (receipt: LogoutReceiptObservation) => Promise<void>
          >
        )[binding];
        await observe(receipt);
      }
      return response;
    };
  }, binding);
  return () => observed;
}

async function signOut(page: Page, email: string): Promise<LogoutObservation> {
  await page
    .locator('header')
    .getByRole('button', { name: 'User', exact: true })
    .click();
  await expect(
    page.getByRole('menu').getByText(email, { exact: true })
  ).toBeVisible();
  const readReceipt = await prepareLogoutReceiptObservation(page);
  const [network] = await Promise.all([
    page
      .waitForResponse(
        (response) =>
          new URL(response.url()).pathname === '/api/auth/signout' &&
          response.request().method() === 'POST'
      )
      .then(async (response) => {
        // Capture headers while the request is still live; retain names/count
        // only, never the raw cookie values.
        const fields = await response.headerValues('set-cookie');
        return {
          httpStatus: response.status(),
          setCookieCount: fields.length,
          expiredNames: fields
            .filter((cookie) => /;\s*max-age=0(?:;|$)/i.test(cookie))
            .map((cookie) => cookie.slice(0, cookie.indexOf('=')))
        };
      }),
    page.getByRole('menuitem', { name: 'Sign out', exact: true }).click()
  ]);
  await expect.poll(() => readReceipt() !== undefined).toBe(true);
  const receipt = readReceipt();
  if (!receipt) throw new Error('Logout browser receipt was not observed');
  expect(receipt.httpStatus).toBe(network.httpStatus);
  return {
    ...network,
    body: { status: receipt.status, code: receipt.code }
  };
}

function expectCleanupResponse(response: LogoutObservation) {
  expect(response.httpStatus).toBe(200);
  expect(response.body).toMatchObject({ status: 'ok' });
  expect(response.expiredNames).toContain(RUSTOK_ACCESS_COOKIE_NAME);
  expect(response.expiredNames).toContain(RUSTOK_SESSION_COOKIE_NAME);
  expect(
    response.expiredNames.some((name) => AUTH_JS_SESSION_COOKIE.test(name))
  ).toBe(true);
}

async function expectSignedOut(page: Page, context: BrowserContext) {
  await expect(page).toHaveURL(/\/auth\/sign-in(?:\?|$)/);
  expect(await currentIdentity(page)).toBeNull();
  // Don't pass credential-bearing cookie objects to assertion diagnostics.
  expect((await browserAuthCookies(context)).map(({ name }) => name)).toEqual(
    []
  );
}

const test = baseTest.extend<{
  faultProxy: Awaited<ReturnType<typeof startSessionFaultProxy>>;
}>({
  faultProxy: async ({ baseURL }, use) => {
    if (baseURL !== 'http://127.0.0.1:' + AUTH_E2E_ADMIN_PORT) {
      throw new Error(
        'The auth recovery suite requires its isolated loopback admin host'
      );
    }
    const proxy = await startSessionFaultProxy(
      process.env.RUSTOK_AUTH_E2E_API_ORIGIN ?? 'http://127.0.0.1:5150'
    );
    try {
      await use(proxy);
    } finally {
      await proxy.close();
    }
  }
});

test('two tabs recover one session after a lost refresh response, then sign out', async ({
  context,
  page,
  faultProxy
}) => {
  const email = await signIn(page);

  // Use quiet same-origin documents so unrelated dashboard queries cannot
  // satisfy the two-request barrier.
  await page.goto('/auth/sign-in?locale=en');
  const peer = await context.newPage();
  await peer.goto('/auth/sign-in?locale=en');
  const identity = await currentIdentity(page);
  if (!identity?.subject || !isCanonicalSessionId(identity.lineage)) {
    throw new Error('Sign-in did not establish a direct session');
  }
  expect(await currentIdentity(peer)).toEqual(identity);
  const expectedRead = {
    status: 200,
    subject: identity.subject,
    errorCount: 0
  };
  expect(await readAuthenticatedUser(page, identity.lineage)).toEqual(
    expectedRead
  );

  const cookieNames = async () =>
    (await browserAuthCookies(context)).map(({ name }) => name);
  expect(await cookieNames()).toEqual(AUTH_COOKIE_NAMES);

  // Model an expired browser access cookie without sleeping or modifying
  // the refresh credential or Auth.js identity.
  await context.clearCookies({ name: RUSTOK_ACCESS_COOKIE_NAME });
  expect(await cookieNames()).toEqual([RUSTOK_SESSION_COOKIE_NAME]);
  faultProxy.arm('refresh');
  const reads = await Promise.all([
    readAuthenticatedUser(page, identity.lineage),
    readAuthenticatedUser(peer, identity.lineage)
  ]);
  expect(reads).toEqual([expectedRead, expectedRead]);
  expect(faultProxy.snapshot()).toMatchObject({
    paired: true,
    dropped: 1,
    refreshStatuses: [200, 200, 200]
  });
  expect(await currentIdentity(page)).toEqual(identity);
  expect(await currentIdentity(peer)).toEqual(identity);
  expect(await cookieNames()).toEqual(AUTH_COOKIE_NAMES);

  const dashboard = await page.goto('/dashboard?locale=en');
  if (!dashboard)
    throw new Error('Dashboard navigation did not return a response');
  const dashboardCookies = (await dashboard.headerValues('set-cookie')).map(
    (field) => field.split('=', 1)[0]
  );
  // Both authenticated proxy navigation and session observation are read-only:
  // an earlier response must never reissue a JWT after confirmed logout.
  expect(
    dashboardCookies.some((name) => AUTH_JS_SESSION_COOKIE.test(name))
  ).toBe(false);
  const sessionResponse = page.waitForResponse(
    (response) => new URL(response.url()).pathname === '/api/auth/session'
  );
  expect(await currentIdentity(page)).toEqual(identity);
  const sessionCookies = (
    await (await sessionResponse).headerValues('set-cookie')
  ).map((field) => field.split('=', 1)[0]);
  expect(sessionCookies.some((name) => AUTH_JS_SESSION_COOKIE.test(name))).toBe(
    false
  );
  const logout = await signOut(page, email);
  expectCleanupResponse(logout);
  expect(faultProxy.snapshot().logoutStatuses).toEqual([200]);
  await expectSignedOut(page, context);

  await peer.goto('/dashboard');
  await expectSignedOut(peer, context);
});

test('an explicit logout retry recovers a lost owner confirmation', async ({
  page,
  context,
  faultProxy
}) => {
  const email = await signIn(page);
  const identity = await currentIdentity(page);
  if (!identity?.subject || !isCanonicalSessionId(identity.lineage)) {
    throw new Error('Sign-in did not establish a direct session');
  }
  const before = await browserAuthCookies(context);
  expect(before.map(({ name }) => name)).toEqual(AUTH_COOKIE_NAMES);

  faultProxy.arm('logout');
  const uncertain = await signOut(page, email);
  expect(uncertain.httpStatus).toBe(503);
  expect(uncertain.setCookieCount).toBe(0);
  expect(uncertain.body).toMatchObject({
    status: 'rejected',
    code: 'SESSION_REVOCATION_UNCONFIRMED'
  });
  await expect(
    page.getByText(
      'Sign-out could not be confirmed. Retry sign-out or reload to check the current session.',
      { exact: true }
    )
  ).toBeVisible();
  await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/);
  expect(faultProxy.snapshot()).toMatchObject({
    logoutStatuses: [200],
    dropped: 1
  });

  const after = await browserAuthCookies(context);
  expect(after.map(({ name }) => name)).toEqual(AUTH_COOKIE_NAMES);
  expect(
    after.every((cookie, index) => cookie.value === before[index]?.value)
  ).toBe(true);
  expect(await currentIdentity(page)).toEqual(identity);

  const confirmed = await signOut(page, email);
  expectCleanupResponse(confirmed);
  expect(faultProxy.snapshot()).toMatchObject({
    logoutStatuses: [200, 200],
    dropped: 1
  });
  await expectSignedOut(page, context);
});

for (const lostCredential of ['Auth.js identity', 'Rustok cookies'] as const) {
  test(`the dashboard resumes its exact location after loss of ${lostCredential}`, async ({
    page,
    context,
    faultProxy
  }) => {
    const email = await signIn(page);
    const target = '/dashboard?locale=en&view=overview#overview';
    await page.goto(target);

    const userMenu = page
      .locator('header')
      .getByRole('button', { name: 'User', exact: true });
    await expect(userMenu).toBeVisible();
    const first = await currentIdentity(page);
    if (!first?.subject || !isCanonicalSessionId(first.lineage)) {
      throw new Error('Sign-in did not establish a direct session');
    }
    expect((await browserAuthCookies(context)).map(({ name }) => name)).toEqual(
      AUTH_COOKIE_NAMES
    );

    if (lostCredential === 'Auth.js identity') {
      // Ask the real Auth.js provider to recheck, as on returning to the tab.
      await context.clearCookies({ name: AUTH_JS_SESSION_COOKIE });
      await page.evaluate(() =>
        document.dispatchEvent(new Event('visibilitychange'))
      );
    } else {
      // Model expiry of the Rustok credentials without dropping Auth.js identity.
      for (const name of AUTH_COOKIE_NAMES)
        await context.clearCookies({ name });
      const rejection = page.waitForResponse(
        (response) =>
          new URL(response.url()).pathname === '/api/rustok/graphql' &&
          response.status() === 401
      );
      await page.reload();
      const response = await rejection;
      expect(await response.headerValue(ADMIN_SESSION_STATE_HEADER)).toBe(
        ADMIN_SESSION_SIGN_IN_REQUIRED
      );
      expect(await response.headerValue(ADMIN_GRAPHQL_DISPATCH_HEADER)).toBe(
        'not-forwarded'
      );
      expect(await response.headerValues('set-cookie')).toEqual([]);
      expect(await currentIdentity(page)).toEqual(first);
    }
    const resume = page.getByRole('button', {
      name: 'Sign in again',
      exact: true
    });
    await expect(resume).toBeVisible();
    await expect(userMenu).toHaveCount(0);
    await expect(
      page.getByRole('button', { name: 'Retry availability check' })
    ).toHaveCount(0);
    expect((await browserAuthCookies(context)).map(({ name }) => name)).toEqual(
      lostCredential === 'Auth.js identity' ? AUTH_COOKIE_NAMES : []
    );
    expect(faultProxy.snapshot().logoutStatuses).toEqual([]);

    await resume.click();
    await expect(page).toHaveURL(
      (url) =>
        url.pathname === '/auth/sign-in' &&
        url.searchParams.get('callbackUrl') === target
    );
    await submitSignIn(page);
    await expect(page).toHaveURL(
      (url) => url.pathname + url.search + url.hash === target
    );
    await expect(userMenu).toBeVisible();
    const next = await currentIdentity(page);
    expect(next?.subject).toBe(first.subject);
    expect(isCanonicalSessionId(next?.lineage)).toBe(true);
    expect(next?.lineage).not.toBe(first.lineage);

    expectCleanupResponse(await signOut(page, email));
    await expectSignedOut(page, context);
  });
}

test('an open profile prompts sign-in after its session is revoked elsewhere', async ({
  baseURL,
  browser,
  page,
  faultProxy
}) => {
  await signIn(page);
  const target = '/dashboard/profile?locale=en&view=sessions#sessions';
  await page.goto(target);
  await expect(
    page.locator('header').getByRole('button', { name: 'User', exact: true })
  ).toBeVisible();
  const refresh = page.getByRole('button', { name: 'Refresh', exact: true });
  await expect(refresh).toBeEnabled();
  const revoked = await currentIdentity(page);
  if (!revoked) throw new Error('No first direct session established');
  expect(await readAuthenticatedUser(page, revoked.lineage)).toMatchObject({
    status: 200,
    subject: revoked.subject,
    errorCount: 0
  });

  const otherContext = await browser.newContext({ baseURL });
  try {
    const otherPage = await otherContext.newPage();
    await signIn(otherPage);
    const active = await currentIdentity(otherPage);
    if (!active) throw new Error('No second direct session established');
    expect(active.subject).toBe(revoked.subject);
    expect(active.lineage).not.toBe(revoked.lineage);

    // Use the ordinary self-service operation from another session of the
    // same disposable account; the first browser still has its own cookies.
    const receipt = await otherPage.evaluate(
      async ({ sessionId, activeId }) => {
        const response = await fetch('/api/rustok/graphql', {
          method: 'POST',
          headers: {
            'content-type': 'application/json',
            'x-rustok-expected-session-id': activeId
          },
          body: JSON.stringify({
            query:
              'mutation RevokeSession($sessionId: String!) { revokeSession(sessionId: $sessionId) { success revoked } }',
            variables: { sessionId }
          })
        });
        const body = await response.json();
        return { status: response.status, result: body.data?.revokeSession };
      },
      { sessionId: revoked.lineage, activeId: active.lineage }
    );
    expect(receipt).toEqual({
      status: 200,
      result: { success: true, revoked: true }
    });

    const [response] = await Promise.all([
      page.waitForResponse(
        (reply) =>
          new URL(reply.url()).pathname === '/api/rustok/graphql' &&
          reply.status() === 401 &&
          /^\s*query Sessions\b/.test(
            reply.request().postDataJSON()?.query ?? ''
          )
      ),
      refresh.click()
    ]);
    expect(await response.headerValue(ADMIN_GRAPHQL_DISPATCH_HEADER)).toBe(
      'not-executed'
    );
    expect(await response.headerValue(ADMIN_SESSION_STATE_HEADER)).toBe(
      ADMIN_SESSION_SIGN_IN_REQUIRED
    );
    expect(await response.headerValues('set-cookie')).toEqual([]);
    expect(await currentIdentity(page)).toEqual(revoked);

    await expect(page).toHaveURL(
      (url) => url.pathname + url.search + url.hash === target
    );
    await expect(refresh).toHaveCount(0);

    await page
      .getByRole('button', { name: 'Sign in again', exact: true })
      .click();
    await expect(page).toHaveURL(
      (url) =>
        url.pathname === '/auth/sign-in' &&
        url.searchParams.get('callbackUrl') === target
    );
    expect(
      await readAuthenticatedUser(otherPage, active.lineage)
    ).toMatchObject({
      status: 200,
      subject: active.subject,
      errorCount: 0
    });
    expect(faultProxy.snapshot().logoutStatuses).toEqual([]);
  } finally {
    await otherContext.close();
  }
});

test('profile writes carry the displayed session and an unconfirmed revocation is never replayed', async ({
  page,
  faultProxy
}) => {
  const email = await signIn(page);
  const identity = await currentIdentity(page);
  if (!identity) throw new Error('No direct session established');

  const scopes = new Map<string, (string | null)[]>();
  const submittedNames: unknown[] = [];
  let authProjectionWrites = 0;
  page.on('request', (request) => {
    if (
      new URL(request.url()).pathname === '/api/auth/session' &&
      request.method() === 'POST'
    ) {
      authProjectionWrites++;
    }
  });
  await page.route('**/api/rustok/graphql', async (route) => {
    const request = route.request();
    const document =
      (request.postDataJSON() as { query?: string } | null)?.query ?? '';
    const operation = document.match(
      /^\s*(?:query|mutation)\s+(AdminProfile|Sessions|UpdateProfile|RevokeAllSessions)\b/
    )?.[1];
    if (!operation) return route.continue();
    const scopesForOperation = scopes.get(operation) ?? [];
    scopesForOperation.push(
      await request.headerValue('x-rustok-expected-session-id')
    );
    scopes.set(operation, scopesForOperation);

    if (operation === 'AdminProfile') return route.continue();
    // The test observes the ordinary UI request and never sends the mock
    // writes to the disposable owner or mutates any real session.
    if (operation === 'Sessions') {
      return route.fulfill({
        json: {
          data: {
            sessions: {
              sessions: [
                {
                  id: 'a0f45123-7a13-4157-a8c0-4ea6df7cb3d1',
                  current: false,
                  createdAt: '2026-01-01T10:00:00Z'
                }
              ]
            }
          }
        }
      });
    }
    if (operation === 'UpdateProfile') {
      const payload = request.postDataJSON() as {
        variables?: { input?: { name?: unknown } };
      } | null;
      const submittedName = payload?.variables?.input?.name;
      submittedNames.push(submittedName);
      return route.fulfill({
        json: {
          data: {
            updateProfile: {
              id: identity.subject,
              name: submittedName === '' ? null : 'Owner-confirmed name',
              email,
              role: 'ADMIN'
            }
          }
        }
      });
    }
    return route.fulfill({
      status: 503,
      headers: { [ADMIN_GRAPHQL_DISPATCH_HEADER]: 'unknown' },
      json: {
        errors: [
          {
            message: 'Response unavailable',
            extensions: {
              code: 'SERVICE_UNAVAILABLE',
              retryable: false
            }
          }
        ]
      }
    });
  });

  await page.goto('/dashboard/profile?locale=en');
  const name = page.getByLabel('Name', { exact: true });
  await name.fill('Requested name');
  await page.getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect(name).toHaveValue('Owner-confirmed name');
  await expect(
    page.locator('header').getByText('Owner-confirmed name', { exact: true })
  ).toBeVisible();
  expect(authProjectionWrites).toBe(0);
  for (const operation of ['AdminProfile', 'Sessions']) {
    const observations = scopes.get(operation) ?? [];
    expect(observations.length).toBeGreaterThan(0);
    expect(new Set(observations)).toEqual(new Set([identity.lineage]));
  }
  await name.fill('   ');
  await page.getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect(name).toHaveValue('');
  expect(submittedNames).toEqual(['Requested name', '']);
  expect(scopes.get('UpdateProfile')).toEqual([
    identity.lineage,
    identity.lineage
  ]);
  const observedLists = scopes.get('Sessions')?.length ?? 0;

  await page
    .getByRole('button', { name: 'Sign Out All Other Sessions', exact: true })
    .click();
  await expect(
    page.getByText(
      'Sign-out could not be confirmed. Refresh the session list before trying again.',
      { exact: true }
    )
  ).toBeVisible();
  await expect(
    page.getByText(
      'The active session list could not be verified. Refresh it to check the current state.',
      { exact: true }
    )
  ).toBeVisible();
  await expect(
    page.getByRole('button', {
      name: 'Sign Out All Other Sessions',
      exact: true
    })
  ).toHaveCount(0);
  expect(scopes.get('RevokeAllSessions')).toEqual([identity.lineage]);
  expect(faultProxy.snapshot().logoutStatuses).toEqual([]);

  await page.getByRole('button', { name: 'Refresh', exact: true }).click();
  await expect(
    page.getByRole('button', {
      name: 'Sign Out All Other Sessions',
      exact: true
    })
  ).toBeVisible();
  expect(scopes.get('Sessions')).toEqual(
    Array(observedLists + 1).fill(identity.lineage)
  );
  expect(scopes.get('RevokeAllSessions')).toEqual([identity.lineage]);

  // Replacing a login in another tab must discard drafts even when it is
  // the same account and workspace. No stale action is replayed.
  const draft = page.getByLabel('New Email Address', { exact: true });
  await draft.fill('unsaved@example.test');
  const secondTab = await page.context().newPage();
  try {
    await signIn(secondTab);
    const replacement = await currentIdentity(secondTab);
    if (!replacement)
      throw new Error('No replacement direct session established');
    expect(replacement.subject).toBe(identity.subject);
    expect(replacement.lineage).not.toBe(identity.lineage);

    await page.bringToFront();
    await page.evaluate(() =>
      document.dispatchEvent(new Event('visibilitychange'))
    );
    await expect
      .poll(() => scopes.get('AdminProfile')?.at(-1))
      .toBe(replacement.lineage);
    await expect(draft).toHaveValue('');
    await expect(
      page.locator('header').getByText('Owner-confirmed name', { exact: true })
    ).toHaveCount(0);
    await expect(
      page.getByRole('button', {
        name: 'Sign Out All Other Sessions',
        exact: true
      })
    ).toBeVisible();
    expect(scopes.get('Sessions')?.at(-1)).toBe(replacement.lineage);
    expect(scopes.get('RevokeAllSessions')).toEqual([identity.lineage]);
  } finally {
    await secondTab.close();
  }
});

test('an email verification receipt preserves sign-in and keeps the token out of referrers', async ({
  page,
  context,
  faultProxy
}) => {
  const email = await signIn(page);
  const identity = await currentIdentity(page);
  if (!identity?.subject || !isCanonicalSessionId(identity.lineage)) {
    throw new Error('Sign-in did not establish a direct session');
  }

  const before = await browserAuthCookies(context);
  faultProxy.arm('verification-receipt');
  await page.goto('/verify-email?locale=en&token=synthetic-verification-token');
  const [receipt] = await Promise.all([
    page.waitForResponse(
      (response) =>
        new URL(response.url()).pathname === '/api/rustok/auth-lifecycle' &&
        response.request().method() === 'POST'
    ),
    page
      .getByRole('button', { name: 'Confirm verification', exact: true })
      .click()
  ]);
  expect(receipt.status()).toBe(200);
  const request = receipt.request();
  const origin = new URL(receipt.url()).origin;
  expect(await request.headerValue('origin')).toBe(origin);
  expect(await request.headerValue('referer')).toBe(origin + '/');
  expect((await request.headerValue('cookie')) === null).toBe(true);
  expect(await receipt.headerValues('set-cookie')).toEqual([]);

  await expect(page.getByRole('status')).toHaveText(
    'Email confirmed. Sign in with the verified account to continue.'
  );
  await expect(
    page.getByRole('link', { name: 'Back to sign in' })
  ).toHaveAttribute('href', '/auth/sign-in');
  await expect(
    page.getByRole('button', { name: 'Confirm verification' })
  ).toHaveCount(0);
  await expect(page).toHaveURL(
    (url) => url.pathname === '/verify-email' && !url.searchParams.has('token')
  );
  expect(await currentIdentity(page)).toEqual(identity);
  expect(faultProxy.snapshot()).toMatchObject({
    verificationReplies: 1,
    logoutStatuses: []
  });
  const after = await browserAuthCookies(context);
  expect(
    after.length === before.length &&
      after.every((cookie, index) => cookie.value === before[index]?.value)
  ).toBe(true);

  await page.goto('/dashboard?locale=en');
  expectCleanupResponse(await signOut(page, email));
  await expectSignedOut(page, context);
});

test('two rapid submissions of the sign-in form create one credential attempt', async ({
  page,
  context,
  faultProxy
}) => {
  const email = requiredEnvironment('RUSTOK_AUTH_E2E_EMAIL');
  let callbacks = 0;
  page.on('request', (request) => {
    if (
      request.method() === 'POST' &&
      new URL(request.url()).pathname === '/api/auth/callback/credentials'
    ) {
      callbacks += 1;
    }
  });
  await page.goto('/auth/sign-in?locale=en');
  await selectTenantIfRequired(page);
  await page.locator('#email').fill(email);
  await page
    .locator('#password')
    .fill(requiredEnvironment('RUSTOK_AUTH_E2E_PASSWORD'));

  await page.locator('form').evaluate((form: HTMLFormElement) => {
    form.requestSubmit();
    form.requestSubmit();
  });
  await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/);
  expect(faultProxy.snapshot().logoutStatuses).toEqual([]);
  expect(callbacks).toBe(1);

  expectCleanupResponse(await signOut(page, email.trim().toLowerCase()));
  await expectSignedOut(page, context);
});
