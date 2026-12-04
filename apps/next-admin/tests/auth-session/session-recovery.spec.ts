import {
  expect,
  test as baseTest,
  type BrowserContext,
  type Page,
  type Response
} from '@playwright/test';
import {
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

const AUTH_COOKIE_NAMES = [
  RUSTOK_ACCESS_COOKIE_NAME,
  RUSTOK_SESSION_COOKIE_NAME
].sort();

async function browserAuthCookies(context: BrowserContext) {
  return (await context.cookies())
    .filter(({ name }) => AUTH_COOKIE_NAMES.includes(name))
    .sort((left, right) => left.name.localeCompare(right.name));
}

async function signIn(page: Page) {
  const tenant = requiredEnvironment('RUSTOK_AUTH_E2E_TENANT');
  const email = requiredEnvironment('RUSTOK_AUTH_E2E_EMAIL');
  const password = requiredEnvironment('RUSTOK_AUTH_E2E_PASSWORD');
  await page.goto('/auth/sign-in?locale=en');
  await page.locator('#tenant').fill(tenant);
  await page.locator('#email').fill(email);
  await page.locator('#password').fill(password);
  await page.locator('button[type="submit"]').click();
  await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/);
  return email.trim().toLowerCase();
}

async function signOut(page: Page, email: string) {
  await page
    .locator('header')
    .getByRole('button', { name: 'User', exact: true })
    .click();
  await expect(
    page.getByRole('menu').getByText(email, { exact: true })
  ).toBeVisible();
  const [logout] = await Promise.all([
    page.waitForResponse(
      (response) =>
        new URL(response.url()).pathname === '/api/auth/signout' &&
        response.request().method() === 'POST'
    ),
    page.getByRole('menuitem', { name: 'Sign out', exact: true }).click()
  ]);
  return logout;
}

async function expectCleanupResponse(response: Response) {
  expect(response.status()).toBe(200);
  expect(await response.json()).toMatchObject({ status: 'ok' });
  const expiredNames = (await response.headerValues('set-cookie'))
    .filter((cookie) => /;\s*max-age=0(?:;|$)/i.test(cookie))
    .map((cookie) => cookie.slice(0, cookie.indexOf('=')));
  expect(expiredNames).toContain(RUSTOK_ACCESS_COOKIE_NAME);
  expect(expiredNames).toContain(RUSTOK_SESSION_COOKIE_NAME);
  expect(
    expiredNames.some((name) =>
      /^(?:__Secure-)?authjs\.session-token(?:\.\d+)?$/.test(name)
    )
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

  await page.goto('/dashboard?locale=en');
  const logout = await signOut(page, email);
  await expectCleanupResponse(logout);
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
  expect(uncertain.status()).toBe(503);
  expect(await uncertain.headerValues('set-cookie')).toEqual([]);
  expect(await uncertain.json()).toMatchObject({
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
  await expectCleanupResponse(confirmed);
  expect(faultProxy.snapshot()).toMatchObject({
    logoutStatuses: [200, 200],
    dropped: 1
  });
  await expectSignedOut(page, context);
});
