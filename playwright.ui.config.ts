import { defineConfig, devices } from '@playwright/test';
import { browserConnection } from './scripts/ci-browser.mjs';
import { freePort } from './scripts/ci-resources.mjs';
const port = (process.env.THELXINOE_UI_PORT ??= String(await freePort()));
const playerPort = (process.env.THELXINOE_PLAYER_PORT ??= String(
  await freePort(),
));

export default defineConfig({
  testDir: 'tests',
  projects: [
    {
      name: 'layout',
      testMatch: [
        'layout.spec.ts',
        'density.spec.ts',
        'smoothness.spec.ts',
        'home.spec.ts',
        'statistics.spec.ts',
        'provider-setup.spec.ts',
        'settings-details.spec.ts',
        'settings-table-motion.spec.ts',
        'seerr.spec.ts',
        'music-requests.spec.ts',
        'service-onboarding.spec.ts',
        'service-updates.spec.ts',
        'service-ownership.spec.ts',
        'server-updates.spec.ts',
        'server-tools.spec.ts',
        'authentication.spec.ts',
        'frontend-ownership.spec.ts',
        'navigation.spec.ts',
        'navigation-cache.spec.ts',
        'youtube-thumbnails.spec.ts',
        'media-deletion.spec.ts',
        'mpv-settings.spec.ts',
        'loading.spec.ts',
        'desktop-startup.spec.ts',
        'desktop-playback.spec.ts',
        'attention.spec.ts',
      ],
    },
    {
      name: 'player',
      testMatch: 'player.spec.ts',
      use: {
        baseURL: `http://127.0.0.1:${playerPort}`,
        viewport: { width: 1280, height: 900 },
      },
    },
  ],
  timeout: 60000,
  expect: { timeout: 15000 },
  workers: process.env.CI ? 2 : undefined,
  use: {
    trace: 'retain-on-failure',
    connectOptions: browserConnection(),
    baseURL: `http://127.0.0.1:${port}`,
    headless: true,
    // The desktop app reads its platform from the user agent; keep it off the test machine's.
    userAgent: devices['Desktop Chrome'].userAgent,
    // The service worker answers asset requests that tests route themselves.
    serviceWorkers: 'block',
    viewport: { width: 1440, height: 1000 },
  },
  webServer: [
    {
      command: `pnpm --dir frontend exec vite preview --host 127.0.0.1 --port ${port} --strictPort`,
      url: `http://127.0.0.1:${port}`,
      reuseExistingServer: false,
    },
    {
      command: `pnpm run dev:web --port ${playerPort} --strictPort`,
      url: `http://127.0.0.1:${playerPort}`,
      reuseExistingServer: false,
    },
  ],
  outputDir: 'test-results/ui',
  reporter: [
    ['list'],
    ['html', { outputFolder: 'playwright-report/ui', open: 'never' }],
  ],
});
