import { expect, test, type Page } from '@playwright/test';
import { current, next } from './helpers/versions';
import { installServerEvents, installUiFixture } from './helpers/ui-fixture';
import type { ServerUpdateStatus } from '../frontend/src/lib/server-updates';

async function setup(
  page: Page,
  options: { desktop?: boolean; loseInstallResponse?: boolean } = {},
) {
  if (options.desktop)
    await page.addInitScript((version) => {
      const bridge = window as unknown as {
        isTauri: boolean;
        __TAURI_INTERNALS__: unknown;
        __TAURI_EVENT_PLUGIN_INTERNALS__: unknown;
      };
      bridge.isTauri = true;
      bridge.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
      let callback = 0;
      bridge.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: 'main' },
          currentWebview: { label: 'main' },
        },
        transformCallback: () => ++callback,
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
          if (command === 'mpv_sessions') return [];
          if (command === 'tools_get') return { tools: [], scripts: [] };
          if (command === 'plugin:app|version') return version;
          if (command === 'desktop_update_status')
            return {
              installed: version,
              supported: true,
              phase: 'idle',
              policy: 'notify',
              release: null,
              error: null,
              received: 0,
              total: 0,
              checked_at: null,
            };
          if (command === 'plugin:event|listen') return ++callback;
          return false;
        },
      };
    }, current);
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'server',
  });
  const events = await installServerEvents(page);
  const status: ServerUpdateStatus = {
    version: current,
    timezone: 'UTC',
    configured: true,
    policy: { policy: 'notify', window_start: 3, window_end: 5 },
    release: { version: next, notes: 'Local candidate' },
    observation: { checked_at: 1, error: null },
    controller: { items: [] },
  };
  let offline = false;
  const commands: { action: string; body: unknown }[] = [];
  await page.route('**/api/v1/admin/product-update{,/**}', async (route) => {
    if (offline) return route.abort('connectionrefused');
    const action = new URL(route.request().url()).pathname.split('/').at(-1)!;
    if (route.request().method() === 'POST') {
      commands.push({ action, body: route.request().postDataJSON() });
      if (action === 'install')
        status.request = {
          id: 'update',
          version: next,
          previous_version: current,
          state: 'pending',
          error: null,
        };
      if (action === 'cancel' && status.request)
        status.request.state = 'cancelled';
      if (action === 'dismiss')
        status.dismissed = route.request().postDataJSON().id;
      if (action === 'install' && options.loseInstallResponse)
        return route.abort('connectionreset');
      return route.fulfill({ json: status.request ?? {} });
    }
    return route.fulfill({ json: status });
  });
  if (options.desktop)
    await page.addInitScript(() => {
      localStorage.setItem(
        `thelxinoe:${location.origin}:layout-fixture:navigation`,
        JSON.stringify({ section: 'Settings', settingsSection: 'server' }),
      );
    });
  await page.goto('/');
  await expect.poll(events.connected).toBe(true);
  const version = page.getByLabel('Server version', { exact: true });
  await expect(
    version.getByRole('button', {
      name: `Update server to ${next}`,
      exact: true,
    }),
  ).toBeVisible();
  const refresh = async () => events.send('product.changed');
  function stage(stage: string) {
    status.controller.items = [
      {
        id: 'update',
        version: next,
        previous_version: current,
        stage,
        error: null,
        snapshot_ready: true,
        recovery_tested: true,
        activation_crossed: false,
        // Controllers without a separate download step pull while preparing.
        ...(stage === 'preparing'
          ? { download: { component: 'server', received: 0, total: null } }
          : {}),
      },
    ];
  }
  return {
    fixture,
    status,
    version,
    commands,
    refresh,
    stage,
    offline: (value: boolean) => {
      offline = value;
    },
  };
}

test('desktop reconciles a lost install acceptance response through pending and committed status', async ({
  page,
}, testInfo) => {
  const flow = await setup(page, { desktop: true, loseInstallResponse: true });
  let reloads = 0;
  page.on('request', (request) => {
    if (request.isNavigationRequest() && request.frame() === page.mainFrame())
      reloads++;
  });
  await flow.version
    .getByRole('button', { name: `Update server to ${next}`, exact: true })
    .click();
  await expect(flow.version.getByRole('button').first()).toHaveAccessibleName(
    'Waiting for the server to be idle',
  );
  flow.stage('preparing');
  await flow.refresh();
  await expect(flow.version.getByRole('button').first()).toHaveAccessibleName(
    'Downloading server update',
  );
  flow.status.version = next;
  flow.status.release = null;
  flow.status.request!.state = 'completed';
  flow.stage('committed');
  await flow.refresh();
  await expect(flow.version.getByRole('status')).toHaveText(
    `Updated to ${next}`,
  );
  await expect(flow.version.locator('strong')).toHaveText(next);
  await expect(flow.version).not.toContainText('Update could not complete');
  expect(reloads).toBe(0);
  expect(flow.fixture.errors).toEqual([]);
  await testInfo.attach('desktop-response-loss-committed', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('Orbit carries the full flow in one fixed, keyboard-accessible control', async ({
  page,
}, testInfo) => {
  const flow = await setup(page);
  const { version } = flow;
  // Cancel follows the Orbit control while the update is queued.
  const button = version.getByRole('button').first();
  await button.focus();
  await expect(version.getByRole('tooltip')).toHaveCSS('opacity', '1');
  await page.keyboard.press('Escape');
  await expect(version.getByRole('tooltip')).toBeHidden();
  const before = await version.locator('strong').boundingBox();
  await testInfo.attach('available', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  await page.keyboard.press('Enter');
  await expect(button).toHaveAccessibleName(
    'Waiting for the server to be idle',
  );
  for (const [stage, title] of [
    ['preparing', 'Downloading server update'],
    ['snapshotting', 'Saving a recovery copy'],
    ['validating', 'Checking the update'],
    ['ready', 'Waiting for the server to be idle'],
    ['preparing-activation', `Installing ${next}`],
  ]) {
    flow.stage(stage);
    await flow.refresh();
    await expect(button).toHaveAccessibleName(title);
    await expect(button).toHaveAttribute('aria-disabled', 'true');
    await button.dispatchEvent('click');
    await expect(version.locator('strong')).toHaveText(current);
    expect(await version.locator('strong').boundingBox()).toEqual(before);
  }
  // A reachable candidate is not accepted until controller health checks finish.
  flow.status.version = next;
  flow.status.controller = { items: [], error: 'Controller unavailable' };
  await flow.refresh();
  await expect(button).toHaveAccessibleName(
    'Reconnecting to the update controller',
  );
  await expect(version.locator('strong')).toHaveText(current);
  delete flow.status.controller.error;
  flow.stage('activating');
  await flow.refresh();
  await expect(version.locator('strong')).toHaveText(current);
  flow.status.release = null;
  flow.stage('committed');
  await flow.refresh();
  await expect(version.locator('strong')).toHaveText(next);
  await expect(version.getByRole('status')).toHaveText(`Updated to ${next}`);
  expect(flow.commands).toEqual([
    { action: 'install', body: { version: next } },
  ]);
  await expect(
    page.getByRole('heading', { name: 'Updates and maintenance' }),
  ).toBeVisible();
  expect(flow.fixture.errors).toEqual([]);
  await testInfo.attach('accepted', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('server settings keep their layout through update states and maintenance reconnects', async ({
  page,
}, testInfo) => {
  await page.clock.install();
  const flow = await setup(page);
  await expect(
    page.getByText('No active playback.', { exact: true }),
  ).toBeVisible();
  const bounds = () =>
    page.evaluate(() =>
      Object.fromEntries(
        [
          'Server version',
          'Server update settings',
          'Server display defaults',
          'Administration overview',
        ].map((label) => {
          const box = document
            .querySelector(`[aria-label="${label}"]`)!
            .getBoundingClientRect();
          return [
            label,
            { x: box.x, y: box.y, width: box.width, height: box.height },
          ];
        }),
      ),
    );
  const before = await bounds();
  const frames = [{ stage: 'available', bounds: before }];
  await flow.version.getByRole('button').click();
  for (const stage of [
    'preparing',
    'snapshotting',
    'validating',
    'ready',
    'activating',
  ]) {
    flow.stage(stage);
    await flow.refresh();
    await expect(flow.version.getByRole('button').first()).toHaveAttribute(
      'aria-disabled',
      'true',
    );
    frames.push({ stage, bounds: await bounds() });
    expect(await bounds()).toEqual(before);
  }
  let sendEvent: ((kind: string) => void) | undefined;
  let disconnect: (() => void) | undefined;
  let connections = 0;
  let eventId = 0;
  await page.routeWebSocket(/\/api\/v1\/events(?:\?|$)/, (socket) => {
    connections++;
    disconnect = () => socket.close();
    sendEvent = (kind) =>
      socket.send(JSON.stringify({ id: ++eventId, kind, payload: {} }));
  });
  await page.route('**/api/v1/auth/event-ticket', (route) =>
    route.fulfill({
      json: { ticket: 'layout', cursor: 0, epoch: 'layout', version: current },
    }),
  );
  await page.reload();
  await expect.poll(() => Boolean(sendEvent)).toBe(true);
  await expect(
    page.getByText('No active playback.', { exact: true }),
  ).toBeVisible();
  await page.route(
    /\/api\/v1\/(auth\/sessions|me\/appearance|admin\/operations)$/,
    (route) =>
      route.fulfill({
        status: 503,
        json: {
          error: {
            code: 'maintenance',
            message: 'The server is preparing an update. Reconnect shortly.',
          },
        },
      }),
  );
  sendEvent!('jobs.changed');
  await page.clock.fastForward(31000);
  await expect(page.getByRole('alert')).toHaveCount(0);
  expect(await bounds()).toEqual(before);
  frames.push({ stage: 'maintenance', bounds: await bounds() });
  disconnect!();
  await page.clock.fastForward(1000);
  await expect.poll(() => connections).toBe(2);
  await expect(
    page.getByText('Appearance preferences could not be loaded.'),
  ).toHaveCount(0);
  expect(await bounds()).toEqual(before);
  await page.route(/\/api\/v1\/(auth\/sessions|admin\/operations)$/, (route) =>
    route.abort('connectionrefused'),
  );
  sendEvent!('jobs.changed');
  await page.clock.fastForward(31000);
  await expect(page.getByRole('alert')).toHaveCount(0);
  expect(await bounds()).toEqual(before);
  frames.push({ stage: 'reconnecting', bounds: await bounds() });
  await testInfo.attach('settings-positions', {
    body: JSON.stringify(frames, null, 2),
    contentType: 'application/json',
  });
  await testInfo.attach('maintenance', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('Orbit survives lost connections, checks without reinstalling, and retries recovered releases', async ({
  page,
}, testInfo) => {
  await page.clock.install();
  const flow = await setup(page);
  const button = flow.version.getByRole('button').first();
  await button.click();
  flow.stage('validating');
  await flow.refresh();
  await expect(button).toHaveAccessibleName('Checking the update');
  flow.offline(true);
  await flow.refresh();
  await expect(button).toHaveAccessibleName('Reconnecting to the server');
  await page.clock.fastForward(115000);
  await expect(button).toHaveAccessibleName('Reconnecting to the server');
  await page.clock.fastForward(10000);
  await expect(button).toHaveAccessibleName('Check server connection');
  await button.click();
  expect(flow.commands).toHaveLength(1);
  flow.offline(false);
  flow.stage('recovering');
  await flow.refresh();
  await expect(button).toHaveAccessibleName('Restoring the previous version');
  flow.stage('recovered');
  await flow.refresh();
  await expect(button).toHaveAccessibleName('Retry server update');
  await expect(flow.version.locator('strong')).toHaveText(current);
  await testInfo.attach('recovered', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  await button.click();
  expect(flow.commands.map((c) => c.action)).toEqual(['install', 'install']);
  // A dismissed failure leaves the release on offer.
  await flow.version
    .getByRole('button', { name: 'Dismiss failed server update', exact: true })
    .click();
  await expect(button).toHaveAccessibleName(`Update server to ${next}`);
  expect(flow.commands.at(-1)).toEqual({
    action: 'dismiss',
    body: { id: 'update' },
  });
  expect(flow.fixture.errors).toEqual([]);
});

test('a queued update can be cancelled until the server is fenced for it', async ({
  page,
}, testInfo) => {
  const flow = await setup(page);
  await flow.version
    .getByRole('button', { name: `Update server to ${next}`, exact: true })
    .click();
  const cancel = flow.version.getByRole('button', {
    name: 'Cancel queued server update',
    exact: true,
  });
  await expect(cancel).toBeVisible();
  flow.stage('snapshotting');
  await flow.refresh();
  await expect(cancel).toHaveCount(0);
  // Validation works on copies while the server runs again.
  flow.stage('validating');
  await flow.refresh();
  await testInfo.attach('cancellable', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  await cancel.click();
  await expect(cancel).toHaveCount(0);
  flow.stage('ready');
  await flow.refresh();
  await expect(
    flow.version.getByRole('button', {
      name: `Update server to ${next}`,
      exact: true,
    }),
  ).toBeVisible();
  expect(flow.commands.map((c) => c.action)).toEqual(['install', 'cancel']);
  expect(flow.fixture.errors).toEqual([]);
});

test('download tracks bytes without pinning its tooltip, and controller reconnect gets two minutes', async ({
  page,
}, testInfo) => {
  await page.clock.install();
  const flow = await setup(page);
  const button = flow.version.getByRole('button').first();
  await button.hover();
  await expect(flow.version.getByRole('tooltip')).toBeVisible();
  await button.click();
  flow.stage('preparing');
  for (const received of [25, 65, 100]) {
    flow.status.controller.items[0].download = {
      component: 'server',
      received,
      total: 100,
    };
    await flow.refresh();
    await expect(flow.version.getByRole('progressbar')).toHaveAttribute(
      'aria-valuenow',
      String(received),
    );
    await expect(flow.version.locator('circle').last()).toHaveAttribute(
      'stroke-dasharray',
      `${received} 100`,
    );
    await expect(flow.version.getByRole('tooltip')).toHaveText(
      'Downloading server update',
    );
  }
  await page.mouse.move(0, 0);
  await expect(flow.version.getByRole('tooltip')).toBeHidden();
  let releaseObservation!: () => void;
  const observation = new Promise<void>((resolve) => {
    releaseObservation = resolve;
  });
  let observations = 0;
  await page.route('**/api/v1/admin/product-update', async (route) => {
    observations++;
    await observation;
    await route.fallback();
  });
  flow.status.controller.error = 'Controller unavailable';
  try {
    await flow.refresh();
    await expect.poll(() => observations).toBeGreaterThan(0);
    await expect(button).toHaveAccessibleName('Downloading server update');
  } finally {
    releaseObservation();
  }
  // The server still answers; only its controller is away.
  await expect(button).toHaveAccessibleName(
    'Reconnecting to the update controller',
  );
  const deadlineStates = [
    { stage: 'observed', time: await page.evaluate(() => Date.now()) },
  ];
  await page.clock.fastForward(115000);
  await expect(button).toHaveAccessibleName(
    'Reconnecting to the update controller',
  );
  deadlineStates.push({
    stage: 'before-deadline',
    time: await page.evaluate(() => Date.now()),
  });
  await testInfo.attach('reconnecting', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  await page.clock.fastForward(10000);
  await expect(button).toHaveAccessibleName('Check update controller');
  deadlineStates.push({
    stage: 'after-deadline',
    time: await page.evaluate(() => Date.now()),
  });
  await testInfo.attach('controller-reconnect-deadline', {
    body: JSON.stringify(deadlineStates, null, 2),
    contentType: 'application/json',
  });
  delete flow.status.controller.error;
  flow.stage('committed');
  flow.status.version = next;
  flow.status.release = null;
  await flow.refresh();
  await expect(flow.version.getByRole('status')).toHaveText(
    `Updated to ${next}`,
  );
  await flow.version
    .getByRole('button', { name: 'Rollback', exact: true })
    .click();
  const modal = page.getByRole('dialog');
  await expect(modal).toContainText(`Rollback to ${current}`);
  await expect(
    modal.getByRole('button', { name: `Restore ${current}`, exact: true }),
  ).toBeDisabled();
  await modal.getByLabel('Type RESTORE to continue').fill('RESTORE');
  await testInfo.attach('rollback', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  // The server waits for requests to drain, then the controller is briefly busy
  // and the fence that rejection leaves refuses one more request.
  const rejections = [
    [409, 'conflict', 'Wait for current requests to finish and try again'],
    [409, 'conflict', 'Another Docker operation is active'],
    [
      503,
      'maintenance',
      'The server is preparing an update. Reconnect shortly.',
    ],
  ];
  let recoveryRequests = 0;
  await page.route(
    '**/api/v1/admin/product-update/*/recover',
    async (route) => {
      const rejection = rejections[recoveryRequests++];
      if (rejection) {
        const [status, code, message] = rejection;
        await route.fulfill({ status, json: { error: { code, message } } });
      } else await route.fallback();
    },
  );
  const restoreButton = modal.getByRole('button', {
    name: `Restore ${current}`,
    exact: true,
  });
  await restoreButton.click();
  await expect.poll(() => recoveryRequests).toBe(1);
  await expect(restoreButton).toBeDisabled();
  await expect(restoreButton).toHaveAttribute('aria-busy', 'true');
  await testInfo.attach('rollback-waiting-for-idle', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  for (let request = 2; request <= 4; request++) {
    await page.clock.runFor(1000);
    await expect.poll(() => recoveryRequests).toBe(request);
  }
  await expect(modal).toHaveCount(0);
  expect(recoveryRequests).toBe(4);
  expect(flow.commands.at(-1)).toEqual({
    action: 'recover',
    body: { confirm: true },
  });
  await expect(page.getByLabel('Client update available')).toHaveCount(0);
  expect(flow.fixture.errors).toEqual([]);
});

test('web clients reload accepted updates and rollbacks without a popup', async ({
  page,
}, testInfo) => {
  await page.clock.install();
  const flow = await setup(page);
  let reloads = 0;
  page.on('request', (request) => {
    if (request.isNavigationRequest() && request.frame() === page.mainFrame())
      reloads++;
  });
  flow.status.version = next;
  flow.status.release = null;
  flow.stage('activating');
  await page.evaluate(
    (version) =>
      window.dispatchEvent(
        new CustomEvent('thelxinoe-web-update', { detail: version }),
      ),
    next,
  );
  await page.clock.fastForward(6000);
  expect(reloads).toBe(0);
  await expect(page.getByLabel('Client update available')).toHaveCount(0);
  flow.stage('committed');
  await page.clock.fastForward(3000);
  await expect.poll(() => reloads).toBe(1);
  await expect(flow.version.locator('strong')).toHaveText(next);
  flow.status.version = current;
  flow.stage('restored');
  await page.evaluate(
    (version) =>
      window.dispatchEvent(
        new CustomEvent('thelxinoe-web-update', { detail: version }),
      ),
    current,
  );
  await expect.poll(() => reloads).toBe(2);
  await expect(flow.version.locator('strong')).toHaveText(current);
  await testInfo.attach('restored-web', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('Orbit remains usable at narrow widths, with reduced motion and both themes', async ({
  page,
}, testInfo) => {
  const flow = await setup(page);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  for (const theme of ['light', 'dark']) {
    await page.evaluate(
      (theme) => (document.documentElement.dataset.theme = theme),
      theme,
    );
    for (const width of [390, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      await flow.version.scrollIntoViewIfNeeded();
      await flow.version.getByRole('button').focus();
      await expect(flow.version.getByRole('tooltip')).toHaveCSS('opacity', '1');
      const bounds = await flow.version.getByRole('tooltip').boundingBox();
      expect(bounds!.x).toBeGreaterThanOrEqual(0);
      expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width);
      await expect
        .poll(() =>
          flow.version.evaluate(
            (node) =>
              node
                .getAnimations({ subtree: true })
                .filter((a) => a.playState === 'running').length,
          ),
        )
        .toBe(0);
      await testInfo.attach(`${theme}-${width}`, {
        body: await page.screenshot({
          path: testInfo.outputPath(`${theme}-${width}.png`),
        }),
        contentType: 'image/png',
      });
    }
  }
  expect(flow.fixture.errors).toEqual([]);
});
