import { expect, test, type Page } from '@playwright/test';
import { current } from './helpers/versions';
import { installUiFixture } from './helpers/ui-fixture';
import { apiVersion } from '../frontend/api-version.mjs';

async function desktopFixture(
  page: Page,
  signedIn = false,
  tools: unknown = { tools: [], mpv: {} },
  updates: unknown = null,
) {
  const fixture = await installUiFixture(page, { signedIn });
  const state = { version: current, tools, updates };
  await page.addInitScript(({ version, tools, updates }) => {
    const bridge = window as unknown as {
      isTauri: boolean;
      startupReveals: { text: string; iconsReady: boolean; theme: string }[];
      openedLinks: string[];
      __TAURI_INTERNALS__: unknown;
      __TAURI_EVENT_PLUGIN_INTERNALS__: unknown;
      emitDesktopEvent: (name: string, payload: unknown) => void;
    };
    bridge.isTauri = true;
    bridge.startupReveals = [];
    bridge.openedLinks = [];
    bridge.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
    let callback = 0;
    const callbacks = new Map<number, (event: unknown) => void>();
    const listeners = new Map<string, number>();
    bridge.emitDesktopEvent = (event, payload) =>
      callbacks.get(listeners.get(event) ?? -1)?.({ event, id: 1, payload });
    bridge.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: 'main' },
        currentWebview: { label: 'main' },
      },
      transformCallback: (handler: (event: unknown) => void) => {
        callbacks.set(++callback, handler);
        return callback;
      },
      unregisterCallback() {},
      async invoke(command: string, args: Record<string, unknown> = {}) {
        if (command === 'server_url') return location.origin;
        if (command === 'backend_request') {
          const response = await fetch(`/api/v1${args.path}`, {
            method: String(args.method),
            headers: { 'Content-Type': 'application/json' },
            ...(args.body ? { body: JSON.stringify(args.body) } : {}),
          });
          return { status: response.status, body: await response.json() };
        }
        if (command === 'finish_startup') {
          bridge.startupReveals.push({
            text: document.body.innerText,
            iconsReady: Array.from(
              document.querySelectorAll<HTMLImageElement>(
                'img[src="/icon.svg"]',
              ),
            ).every((image) => image.complete && image.naturalWidth > 0),
            theme: document.documentElement.dataset.theme ?? '',
          });
          return;
        }
        if (command === 'open_external_url') {
          if (String(args.value).startsWith('https://unsupported.example/'))
            throw 'Invalid external URL';
          bridge.openedLinks.push(String(args.value));
          return;
        }
        if (command === 'mpv_sessions') return [];
        if (command === 'tools_get') return tools;
        if (command === 'plugin:app|version') return version;
        if (command === 'desktop_update_status') return updates;
        if (command === 'plugin:event|listen') {
          listeners.set(String(args.event), Number(args.handler));
          return ++callback;
        }
        return false;
      },
    };
    localStorage.setItem(
      `thelxinoe:${location.origin}:layout-fixture:navigation`,
      JSON.stringify({ section: 'Settings', settingsSection: 'account' }),
    );
  }, state);
  return fixture;
}

test('desktop update and tool activity reaches settings navigation independently of server connectivity', async ({
  page,
}, testInfo) => {
  const fixture = await desktopFixture(page, true);
  await page.goto('/');
  const settings = page.getByRole('link', { name: 'Settings', exact: true });
  await expect(settings).toBeVisible();
  const emit = (name: string, payload: unknown) =>
    page.evaluate(
      ({ name, payload }) =>
        (
          window as unknown as {
            emitDesktopEvent: (name: string, payload: unknown) => void;
          }
        ).emitDesktopEvent(name, payload),
      { name, payload },
    );
  await emit('desktop-update-changed', {
    phase: 'downloading',
    installed: current,
    policy: 'automatic',
    release: null,
    received: 1,
    total: 2,
    error: null,
  });
  const nav = page.getByRole('navigation', { name: 'Settings navigation' });
  const marker = nav
    .getByRole('link', { name: 'Desktop', exact: true })
    .locator('[data-activity-state]');
  await expect(marker).toHaveAttribute('data-activity-state', 'running');
  await expect(marker).toHaveAttribute(
    'aria-label',
    /Downloading desktop update/,
  );
  await expect(settings.locator('[data-activity-state]')).toHaveCount(0);
  await page.route('**/api/v1/me/attention', (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Unavailable' } },
    }),
  );
  await page.evaluate(() =>
    window.dispatchEvent(new Event('thelxinoe-attention-refresh')),
  );
  await expect(marker).toHaveAttribute('data-activity-state', 'running');
  await emit('desktop-update-changed', { phase: 'waiting' });
  await expect(marker).toHaveAttribute('data-activity-state', 'queued');
  await emit('desktop-update-changed', { phase: 'idle' });
  await expect(marker).toHaveCount(0);
  await emit('tools-progress', {
    tool: 'ffmpeg',
    phase: 'verifying',
    packageId: 'next',
    downloaded: 2,
    total: 2,
    error: null,
  });
  const tools = nav
    .getByRole('link', { name: 'MPV', exact: true })
    .locator('[data-activity-state]');
  await expect(tools).toHaveAttribute('data-activity-state', 'running');
  await expect(tools).toHaveAttribute('aria-label', /Verifying FFmpeg/);
  await page.screenshot({
    path: testInfo.outputPath('desktop-tool-activity.png'),
  });
  await emit('tools-progress', { tool: 'ffmpeg', phase: 'complete' });
  await expect(tools).toHaveCount(0);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test.describe('on Linux', () => {
  test.use({
    userAgent:
      'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15',
  });
  test('desktop offers a managed MPV beside the system one, and updates only its package', async ({
    page,
  }) => {
    const updates = {
      installed: current,
      supported: false,
      phase: 'idle',
      policy: 'notify',
      release: null,
      hold: null,
      error: null,
      received: 0,
      total: 0,
      checked_at: null,
    };
    const tools = {
      tools: [
        {
          id: 'mpv',
          preference: {
            source: 'system',
            customPath: null,
            active: null,
            previous: null,
            pinned: false,
            updatePolicy: 'automatic',
            channel: 'recommended',
            enabled: false,
            heldVersions: [],
          },
          diagnostic: {
            kind: 'mpv',
            detected: true,
            path: '/usr/bin/mpv',
            version: 'mpv v0.41.0',
            source: 'PATH',
            warning: null,
            updateAvailable: false,
            error: null,
          },
          checkedAt: null,
          selectedPath: null,
          importedPaths: [],
          versions: [],
          installed: [],
          inUse: [],
        },
      ],
      mpv: { source: 'native', directory: null },
      operation: {
        tool: null,
        packageId: null,
        phase: '',
        downloaded: 0,
        total: 0,
        error: null,
      },
      lastChecked: null,
      catalogError: null,
      directory: '/home/viewer/.local/share/app.thelxinoe.desktop/tools',
    };
    const fixture = await desktopFixture(page, true, tools, updates);
    await page.goto('/');
    const nav = page.getByRole('navigation', { name: 'Settings navigation' });
    await nav.getByRole('link', { name: 'Desktop', exact: true }).click();
    await expect(page.getByLabel('Desktop version')).toBeVisible();
    await expect(page.getByText('Server address')).toBeVisible();
    await expect(
      page.getByRole('button', { name: /desktop updates/ }),
    ).toHaveCount(0);
    await expect(page.getByText('Desktop updates')).toHaveCount(0);
    await page.evaluate(
      (payload) =>
        (
          window as unknown as {
            emitDesktopEvent: (name: string, payload: unknown) => void;
          }
        ).emitDesktopEvent('desktop-update-changed', payload),
      { ...updates, supported: true },
    );
    await expect(
      page.getByRole('button', { name: 'Check for desktop updates' }),
    ).toBeVisible();
    await expect(page.getByText('Desktop updates')).toBeVisible();
    await nav.getByRole('link', { name: 'MPV', exact: true }).click();
    await page.getByText('mpv v0.41.0').click();
    await expect(
      page.getByRole('button', { name: 'Auto-detect' }),
    ).toBeVisible();
    await expect(page.getByText('/usr/bin/mpv')).toBeVisible();
    for (const family of ['Inter Variable', 'JetBrains Mono Variable'])
      await expect
        .poll(() =>
          page.evaluate(
            (family) =>
              [...document.fonts].some(
                (font) =>
                  font.family.includes(family) && font.status === 'loaded',
              ),
            family,
          ),
        )
        .toBe(true);
    await expect(
      page.getByRole('button', { name: 'Managed by Thelxinoe' }),
    ).toHaveAttribute('aria-pressed', 'false');
    await expect(
      page.getByRole('button', { name: 'Use my installation' }),
    ).toHaveAttribute('aria-pressed', 'true');
    expect(fixture.errors).toEqual([]);
    expect(fixture.unexpected).toEqual([]);
  });
});

test('desktop opens new-tab links in the system browser', async ({ page }) => {
  const fixture = await desktopFixture(page, true);
  await page.goto('/');
  await expect(
    page.getByRole('link', { name: 'Settings', exact: true }),
  ).toBeVisible();
  const popups: string[] = [];
  page.on('popup', (popup) => popups.push(popup.url()));
  for (const href of [
    'https://github.com/TRaSH-Guides/Guides',
    'https://unsupported.example/',
  ])
    await page.evaluate((href) => {
      const link = document.createElement('a');
      link.href = href;
      link.target = '_blank';
      link.textContent = href;
      document.body.append(link);
    }, href);
  await page.getByRole('link', { name: 'https://github.com/' }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as unknown as { openedLinks: string[] }).openedLinks,
      ),
    )
    .toEqual(['https://github.com/TRaSH-Guides/Guides']);
  await page
    .getByRole('link', { name: 'https://unsupported.example/' })
    .click();
  await expect(page.getByRole('alert')).toContainText('Could not open link');
  await expect(page.getByRole('alert')).toContainText('Invalid external URL');
  expect(popups).toEqual([]);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

function reveals(page: Page) {
  return page.evaluate(
    () =>
      (
        window as unknown as {
          startupReveals: {
            text: string;
            iconsReady: boolean;
            theme: string;
          }[];
        }
      ).startupReveals,
  );
}

test('desktop waits for its connection screen and icon before revealing the window', async ({
  page,
}, testInfo) => {
  const fixture = await desktopFixture(page);
  let releaseHealth!: () => void;
  const healthGate = new Promise<void>((resolve) => (releaseHealth = resolve));
  await page.route('**/api/v1/health', async (route) => {
    await healthGate;
    await route.fulfill({ json: { api_version: apiVersion() } });
  });
  let releaseIcon!: () => void;
  const iconGate = new Promise<void>((resolve) => (releaseIcon = resolve));
  await page.route('**/icon.svg', async (route) => {
    await iconGate;
    await route.continue();
  });
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page.getByText('Connecting to your library…')).toBeVisible();
  expect(await reveals(page)).toEqual([]);
  releaseHealth();
  await expect(
    page.getByRole('heading', { name: 'Welcome back' }),
  ).toBeVisible();
  expect(await reveals(page)).toEqual([]);
  releaseIcon();
  await expect.poll(() => reveals(page)).toHaveLength(1);
  const [reveal] = await reveals(page);
  expect(reveal.text).toContain('Server address');
  expect(reveal.text).toContain('Welcome back');
  expect(reveal.text).not.toContain('Connecting to your library…');
  expect(reveal.iconsReady).toBe(true);
  expect(fixture.errors).toEqual([]);
  await testInfo.attach('connection-ready', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('desktop restores the signed-in appearance and navigation before revealing the window', async ({
  page,
}, testInfo) => {
  const fixture = await desktopFixture(page, true);
  let releasePreferences!: () => void;
  const gate = new Promise<void>((resolve) => (releasePreferences = resolve));
  await page.route('**/api/v1/me/preferences', async (route) => {
    await gate;
    await route.fulfill({ json: { timezone: 'UTC', time_format: '24h' } });
  });
  await page.route('**/api/v1/me/appearance', (route) =>
    route.fulfill({ json: { theme: 'dark', sidebar_collapsed: true } }),
  );
  await page.goto('/');
  await expect(page.getByText('Connecting to your library…')).toBeVisible();
  expect(await reveals(page)).toEqual([]);
  releasePreferences();
  await expect.poll(() => reveals(page)).toHaveLength(1);
  const [reveal] = await reveals(page);
  expect(reveal.theme).toBe('dark');
  expect(reveal.text).toContain('Your display preferences');
  await expect(
    page.getByRole('button', { name: 'Sign out', exact: true }),
  ).toBeVisible();
  expect(reveal.text).not.toContain('Connecting to your library…');
  expect(fixture.errors).toEqual([]);
  await testInfo.attach('signed-in-ready', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

for (const scenario of ['offline', 'incompatible', 'setup'] as const) {
  test(`desktop reveals a usable ${scenario} screen after startup`, async ({
    page,
  }, testInfo) => {
    const fixture = await desktopFixture(page);
    if (scenario === 'offline')
      await page.route('**/api/v1/health', (route) =>
        route.fulfill({
          status: 503,
          json: {
            error: { message: 'Cannot connect to the configured server' },
          },
        }),
      );
    if (scenario === 'incompatible')
      await page.route('**/api/v1/health', (route) =>
        route.fulfill({ json: { api_version: 99 } }),
      );
    if (scenario === 'setup')
      await page.route('**/api/v1/setup', (route) =>
        route.fulfill({ json: { setup_required: true } }),
      );
    await page.goto('/');
    await expect.poll(() => reveals(page)).toHaveLength(1);
    const [reveal] = await reveals(page);
    expect(reveal.text).not.toContain('Connecting to your library…');
    if (scenario === 'offline') {
      expect(reveal.text).toContain('Cannot connect to the configured server');
      await expect(page.getByLabel('Server address')).toBeEditable();
    } else if (scenario === 'incompatible') {
      expect(reveal.text).toContain('Update required');
      await expect(
        page.getByRole('button', { name: 'Connect to server' }),
      ).toBeEnabled();
    } else {
      expect(reveal.text).toContain('Welcome to Thelxinoe');
      await expect(
        page.getByLabel('Confirm password', { exact: true }),
      ).toBeEditable();
    }
    expect(fixture.errors).toEqual([]);
    await testInfo.attach(`${scenario}-ready`, {
      body: await page.screenshot(),
      contentType: 'image/png',
    });
  });
}
