import { randomBytes } from 'node:crypto';
import { defineConfig, devices } from '@playwright/test';

const origin = 'http://127.0.0.1:3267';
const fixtureOrigin = 'http://127.0.0.1:3268';
const authSecret = randomBytes(32).toString('hex');
const standalone = '.next/standalone/apps/next-admin';

export default defineConfig({
  testDir: './tests/csp-shell',
  outputDir: 'test-results/csp-shell',
  workers: 1,
  forbidOnly: true,
  retries: 0,
  reporter: 'list',
  use: {
    ...devices['Desktop Chrome'],
    baseURL: origin,
    trace: 'off',
    screenshot: 'off'
  },
  webServer: {
    command: [
      'npm run build',
      `cp -R .next/static ${standalone}/.next/`,
      `cp -R public ${standalone}/`,
      'mkdir -p .next/standalone/packages/richtext',
      'cp -R ../../packages/richtext/dist .next/standalone/packages/richtext/',
      `node ${standalone}/server.js`
    ].join(' && '),
    url: origin + '/auth/sign-in',
    reuseExistingServer: false,
    timeout: 240_000,
    env: {
      HOSTNAME: '127.0.0.1',
      PORT: '3267',
      AUTH_URL: origin,
      NEXTAUTH_URL: origin,
      AUTH_SECRET: authSecret,
      NEXTAUTH_SECRET: authSecret,
      RUSTOK_API_URL: fixtureOrigin,
      NEXT_PUBLIC_API_URL: fixtureOrigin,
      NEXT_PUBLIC_SENTRY_DISABLED: 'true',
      NEXT_TELEMETRY_DISABLED: '1',
      RUSTOK_STRICT_CSP: '1'
    }
  }
});
