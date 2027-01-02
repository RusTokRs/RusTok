import { randomBytes } from 'node:crypto';
import { defineConfig, devices } from '@playwright/test';

const origin = 'http://127.0.0.1:3265';
const fixtureOrigin = 'http://127.0.0.1:3266';
const authSecret = randomBytes(32).toString('hex');
const standalone = '.next/standalone/apps/next-admin';

export default defineConfig({
  testDir: './tests/module-navigation',
  outputDir: 'test-results/module-navigation',
  workers: 1,
  forbidOnly: true,
  retries: 0,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: 'list',
  use: {
    ...devices['Desktop Chrome'],
    baseURL: origin,
    trace: 'off',
    screenshot: 'off',
    launchOptions: {
      executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE
    }
  },
  webServer: {
    command: process.env.RUSTOK_MODULE_NAVIGATION_PREBUILT === '1'
      ? `node ${standalone}/server.js`
      : [
      'npm run build',
      `cp -R .next/static ${standalone}/.next/`,
      `cp -R public ${standalone}/`,
      `node ${standalone}/server.js`
    ].join(' && '),
    url: origin + '/auth/sign-in',
    reuseExistingServer: false,
    timeout: 180_000,
    env: {
      HOSTNAME: '127.0.0.1',
      PORT: '3265',
      AUTH_URL: origin,
      NEXTAUTH_URL: origin,
      AUTH_SECRET: authSecret,
      NEXTAUTH_SECRET: authSecret,
      RUSTOK_API_URL: fixtureOrigin,
      NEXT_PUBLIC_API_URL: fixtureOrigin,
      NEXT_PUBLIC_SENTRY_DISABLED: 'true',
      RUSTOK_STRICT_CSP: '1'
    }
  }
});
