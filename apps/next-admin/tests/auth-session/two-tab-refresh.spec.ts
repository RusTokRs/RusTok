import { expect, test, type Page } from '@playwright/test';
import {
  RUSTOK_ACCESS_COOKIE_NAME,
  RUSTOK_SESSION_COOKIE_NAME,
  isCanonicalSessionId
} from '../../src/shared/api/auth-session';
import { startRefreshFaultProxy } from './refresh-fault-proxy';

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

test('two tabs recover one session after a lost refresh response, then sign out', async ({
  context,
  page
}) => {
  const tenant = requiredEnvironment('RUSTOK_AUTH_E2E_TENANT');
  const email = requiredEnvironment('RUSTOK_AUTH_E2E_EMAIL');
  const password = requiredEnvironment('RUSTOK_AUTH_E2E_PASSWORD');
  const proxy = await startRefreshFaultProxy(
    process.env.RUSTOK_AUTH_E2E_API_ORIGIN ?? 'http://127.0.0.1:5150'
  );

  try {
    await page.goto('/auth/sign-in?locale=en');
    await page.locator('#tenant').fill(tenant);
    await page.locator('#email').fill(email);
    await page.locator('#password').fill(password);
    await page.locator('button[type="submit"]').click();
    await expect(page).toHaveURL(/\/dashboard(?:[/?]|$)/);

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

    const relevantCookieNames = () =>
      context.cookies().then((cookies) =>
        cookies
          .map(({ name }) => name)
          .filter(
            (name) =>
              name === RUSTOK_ACCESS_COOKIE_NAME ||
              name === RUSTOK_SESSION_COOKIE_NAME
          )
          .sort()
      );
    expect(await relevantCookieNames()).toEqual(
      [RUSTOK_ACCESS_COOKIE_NAME, RUSTOK_SESSION_COOKIE_NAME].sort()
    );

    // Model an expired browser access cookie without sleeping or modifying
    // the refresh credential or Auth.js identity.
    await context.clearCookies({ name: RUSTOK_ACCESS_COOKIE_NAME });
    expect(await relevantCookieNames()).toEqual([RUSTOK_SESSION_COOKIE_NAME]);
    proxy.arm();
    const reads = await Promise.all([
      readAuthenticatedUser(page, identity.lineage),
      readAuthenticatedUser(peer, identity.lineage)
    ]);
    expect(reads).toEqual([expectedRead, expectedRead]);
    expect(proxy.snapshot()).toMatchObject({
      paired: true,
      dropped: 1,
      refreshStatuses: [200, 200, 200]
    });
    expect(await currentIdentity(page)).toEqual(identity);
    expect(await currentIdentity(peer)).toEqual(identity);
    expect(await relevantCookieNames()).toEqual(
      [RUSTOK_ACCESS_COOKIE_NAME, RUSTOK_SESSION_COOKIE_NAME].sort()
    );

    await page.goto('/dashboard?locale=en');
    await page
      .locator('header')
      .getByRole('button', { name: 'User', exact: true })
      .click();
    await expect(
      page
        .getByRole('menu')
        .getByText(email.trim().toLowerCase(), { exact: true })
    ).toBeVisible();
    const [logout] = await Promise.all([
      page.waitForResponse(
        (response) =>
          new URL(response.url()).pathname === '/api/auth/signout' &&
          response.request().method() === 'POST'
      ),
      page.getByRole('menuitem', { name: 'Sign out', exact: true }).click()
    ]);
    expect(logout.status()).toBe(200);
    expect(await logout.json()).toMatchObject({ status: 'ok' });
    expect(proxy.snapshot().logoutStatuses).toEqual([200]);
    await expect(page).toHaveURL(/\/auth\/sign-in(?:\?|$)/);
    expect(await currentIdentity(page)).toBeNull();
    expect(await relevantCookieNames()).toEqual([]);

    await peer.goto('/dashboard');
    await expect(peer).toHaveURL(/\/auth\/sign-in(?:\?|$)/);
    expect(await currentIdentity(peer)).toBeNull();
  } finally {
    await proxy.close();
  }
});
