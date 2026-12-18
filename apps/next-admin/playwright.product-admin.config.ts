import { defineConfig, devices } from '@playwright/test';

/**
 * Product admin evidence suite (audit runbook §19.4 / §19.5).
 *
 * Normal runs use an already-running PostgreSQL + Axum + Next Admin stack.
 * The server integration fixture can instead start Next Admin on a dedicated
 * loopback port, pointing its server components at that fixture's real Axum
 * router. It never runs the catalog against a backend-less Next instance.
 */
const localNextPort = process.env.RUSTOK_PRODUCT_AXES_LOCAL_NEXT_PORT;
const chromiumExecutable = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;

export default defineConfig({
  webServer:
    localNextPort && /^\d{1,5}$/u.test(localNextPort)
      ? {
          command: `node node_modules/next/dist/bin/next dev --hostname 127.0.0.1 --port ${localNextPort}`,
          url: `http://127.0.0.1:${localNextPort}/auth/sign-in`,
          reuseExistingServer: false,
          timeout: 120_000,
          stderr: 'pipe'
        }
      : undefined,
  testDir: './tests/product-admin',
  fullyParallel: false,
  forbidOnly: true,
  retries: 0,
  workers: 1,
  timeout: 180_000,
  expect: {
    timeout: 15_000
  },
  reporter: [['list']],
  use: {
    trace: 'off',
    screenshot: 'only-on-failure',
    video: 'off'
  },
  projects: [
    {
      name: 'product-admin-chromium',
      use: {
        ...devices['Desktop Chrome'],
        launchOptions: chromiumExecutable
          ? { executablePath: chromiumExecutable }
          : undefined
      }
    }
  ],
  outputDir: 'test-results-product-admin'
});
