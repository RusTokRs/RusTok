import { randomBytes } from 'node:crypto';
import { defineConfig, devices } from '@playwright/test';

const backendOrigin = 'http://127.0.0.1:5150';
const port = 3517;
const nextOrigin = 'http://127.0.0.1:' + port;
const authSecret = randomBytes(32).toString('hex');

if (process.env.RUSTOK_BACKUP_BROWSER_DISPOSABLE !== '1') {
  throw new Error(
    'This profile requires the isolated Core Backup browser fixture.'
  );
}

export default defineConfig({
  testDir: './tests/backup-admin',
  testMatch: 'catalog.spec.ts',
  outputDir: 'test-results-backup-admin',
  forbidOnly: true,
  retries: 0,
  fullyParallel: false,
  workers: 1,
  timeout: 180_000,
  expect: { timeout: 20_000 },
  reporter: 'list',
  use: {
    locale: 'en-US',
    trace: 'off',
    screenshot: 'off',
    video: 'off'
  },
  webServer: {
    command: 'npm run dev -- --hostname 127.0.0.1 --port ' + port,
    url: nextOrigin + '/auth/sign-in',
    reuseExistingServer: false,
    timeout: 120_000,
    env: {
      AUTH_URL: nextOrigin,
      NEXTAUTH_URL: nextOrigin,
      AUTH_SECRET: authSecret,
      NEXTAUTH_SECRET: authSecret,
      RUSTOK_API_URL: backendOrigin,
      NEXT_PUBLIC_API_URL: backendOrigin,
      NEXT_PUBLIC_SENTRY_DISABLED: 'true',
      // Only the Playwright worker can supply the fixture host credential;
      // the Next process receives it from the actual ingress request as usual.
      RUSTOK_BACKUP_BROWSER_HOST_TOKEN: '',
      RUSTOK_BACKUP_BROWSER_MANAGE_TOKEN: '',
      RUSTOK_BACKUP_CONTROL_DATABASE_URL: '',
      SUPERADMIN_EMAIL: '',
      SUPERADMIN_PASSWORD: ''
    }
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }]
});
