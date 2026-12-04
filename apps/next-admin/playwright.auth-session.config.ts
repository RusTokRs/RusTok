import { randomBytes } from 'node:crypto';
import { defineConfig, devices } from '@playwright/test';

import {
  AUTH_E2E_ADMIN_PORT as adminPort,
  AUTH_E2E_PROXY_PORT as proxyPort
} from './tests/auth-session/session-fault-proxy';

const proxyOrigin = 'http://127.0.0.1:' + proxyPort;
const adminOrigin = 'http://127.0.0.1:' + adminPort;
const authSecret = randomBytes(32).toString('hex');

export default defineConfig({
  testDir: './tests/auth-session',
  outputDir: 'test-results-auth-session',
  forbidOnly: true,
  retries: 0,
  workers: 1,
  timeout: 120_000,
  expect: { timeout: 20_000 },
  use: {
    baseURL: adminOrigin,
    trace: 'off',
    screenshot: 'off',
    video: 'off'
  },
  webServer: {
    command: 'npm run dev -- --hostname 127.0.0.1 --port ' + adminPort,
    url: adminOrigin + '/auth/sign-in',
    reuseExistingServer: false,
    timeout: 120_000,
    env: {
      AUTH_URL: adminOrigin,
      NEXTAUTH_URL: adminOrigin,
      AUTH_SECRET: authSecret,
      NEXTAUTH_SECRET: authSecret,
      RUSTOK_API_URL: proxyOrigin,
      NEXT_PUBLIC_API_URL: proxyOrigin,
      NEXT_PUBLIC_SENTRY_DISABLED: 'true',
      // Credentials are for the Playwright worker, not the Next process.
      RUSTOK_AUTH_E2E_EMAIL: '',
      RUSTOK_AUTH_E2E_PASSWORD: '',
      RUSTOK_AUTH_E2E_TENANT: ''
    }
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }]
});
