import { expect, test } from '@playwright/test';
import { installServerEvents, installUiFixture } from './helpers/ui-fixture';

test('auto-delete policies save on change and Audit owns scheduled deletions and outcomes', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, { role: 'admin' });
  const policies = ['movies', 'shows', 'videos'].map((domain) => ({
    domain,
    enabled: false,
    grace_seconds: domain === 'videos' ? 86400 : 604800,
    exclude_specials: true,
    trigger_users: [],
    storage_limit_bytes: 100_000_000_000,
    exclude_from_lists: domain === 'movies',
    remove_from_manager: false,
  }));
  const writes: { domain: string; value: (typeof policies)[number] }[] = [];
  let rejectNextVideoSave = false;
  // Outcomes beyond the latest ones the server lists.
  const olderOutcomes = 250;
  const items = [
    {
      id: 'video-pending',
      domain: 'videos',
      video_id: 'abcdefghijk',
      title: 'Shared video',
      state: 'pending',
      reason: 'watched',
      due_at: Math.floor(Date.now() / 1000) + 86400,
      error: null,
      watched_users: ['Alice', 'Bob'],
    },
    {
      id: 'movie-pending',
      domain: 'movies',
      media_id: 'movie',
      title: 'Arrival',
      state: 'pending',
      reason: 'watched',
      due_at: 1791648000,
      error: 'Manager has a download queued for this title',
      watched_users: ['Alice', 'Bob'],
    },
  ];
  await page.route('**/api/v1/admin/retention**', async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith('/retention/deletions')) {
      const pending = items.filter((item) => item.state === 'pending').length;
      return route.fulfill({
        json: {
          items,
          totals: {
            pending,
            history: items.length - pending + olderOutcomes,
          },
        },
      });
    }
    if (path.endsWith('/retention'))
      return route.fulfill({
        json: {
          policies,
          users: [
            { id: 'alice', username: 'Alice' },
            { id: 'bob', username: 'Bob' },
          ],
          video_usage: {
            unpinned_bytes: 28_000_000_000,
            pinned_bytes: 180_000_000_000,
            waiting: 1,
          },
        },
      });
    if (path.includes('/policy/')) {
      if (path.endsWith('/videos') && rejectNextVideoSave) {
        rejectNextVideoSave = false;
        return route.fulfill({
          status: 503,
          json: { message: 'Temporary failure' },
        });
      }
      writes.push({
        domain: path.split('/').at(-1)!,
        value: route.request().postDataJSON(),
      });
      Object.assign(
        policies.find((p) => path.endsWith('/' + p.domain))!,
        route.request().postDataJSON(),
      );
      return route.fulfill({ json: { saved: true } });
    }
    const item = items.find((i) => path.includes('/' + i.id + '/'));
    if (item) {
      item.state = path.endsWith('/keep') ? 'kept' : 'complete';
      return route.fulfill({ json: { saved: true } });
    }
    return route.fulfill({ status: 404, json: {} });
  });
  await page.goto('/');
  await page
    .getByRole('navigation', { name: 'Settings navigation' })
    .getByRole('link', { name: 'Auto-delete', exact: true })
    .click();
  const movies = page.getByRole('group', { name: 'Movies', exact: true });
  const videos = page.getByRole('group', {
    name: 'Video downloads',
    exact: true,
  });
  await expect(
    movies.getByRole('switch', { name: 'Auto-delete watched movies' }),
  ).toBeDisabled();
  await movies.getByRole('checkbox', { name: 'Alice', exact: true }).check();
  await movies.getByRole('checkbox', { name: 'Bob', exact: true }).check();
  await movies
    .getByRole('switch', { name: 'Auto-delete watched movies' })
    .check();
  await expect
    .poll(() => policies[0].enabled && policies[0].trigger_users.length === 2)
    .toBe(true);
  await expect(
    movies.getByRole('switch', { name: "Add to Radarr's exclusion list" }),
  ).toBeChecked();
  await movies.getByRole('switch', { name: 'Remove from Radarr' }).check();
  await movies
    .getByRole('switch', { name: "Add to Radarr's exclusion list" })
    .uncheck();
  await expect
    .poll(() => [
      policies[0].remove_from_manager,
      policies[0].exclude_from_lists,
    ])
    .toEqual([true, false]);
  const shows = page.getByRole('group', { name: 'Show seasons', exact: true });
  await shows.getByRole('checkbox', { name: 'Alice', exact: true }).check();
  await shows
    .getByRole('switch', { name: 'Auto-delete watched seasons' })
    .check();
  await expect(
    shows.getByRole('switch', { name: 'Exclude specials (Season 0)' }),
  ).toBeVisible();
  await expect(shows.getByText(/exclusion list/)).toHaveCount(0);
  await expect(
    page
      .locator('.settings-content')
      .getByRole('button', { name: /save|refresh/i }),
  ).toHaveCount(0);
  await expect(
    page.getByRole('region', { name: 'Scheduled deletions' }),
  ).toHaveCount(0);
  await expect(page.getByText('Deletion history', { exact: true })).toHaveCount(
    0,
  );
  await expect(
    movies.getByRole('checkbox', { name: 'Bob', exact: true }),
  ).toBeChecked();
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toHaveValue('100');
  await expect(videos.getByText(/180.*GB/)).toBeVisible();
  await expect(
    videos.getByLabel('Delete after (days)', { exact: true }),
  ).toHaveCount(0);
  await videos
    .getByLabel('Delete downloads', { exact: true })
    .selectOption('after-watching');
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toBeVisible();
  await expect(
    videos.getByLabel('Delete after (days)', { exact: true }),
  ).toHaveValue('1');
  await expect(videos.getByRole('switch')).toHaveCount(0);
  await videos
    .getByLabel('Unpinned storage limit (GB)', { exact: true })
    .fill('125');
  expect(policies[2].storage_limit_bytes).toBe(100_000_000_000);
  await videos
    .getByLabel('Unpinned storage limit (GB)', { exact: true })
    .blur();
  await expect
    .poll(() => policies[2].storage_limit_bytes)
    .toBe(125_000_000_000);
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toHaveValue('125');
  const limit = videos.getByLabel('Unpinned storage limit (GB)', {
    exact: true,
  });
  await limit.fill('10');
  await limit.blur();
  expect(
    await limit.evaluate(
      (input: HTMLInputElement) => input.validity.rangeUnderflow,
    ),
  ).toBe(true);
  expect(policies[2].storage_limit_bytes).toBe(125_000_000_000);
  await limit.fill('125');
  await limit.blur();
  await videos.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: testInfo.outputPath('auto-delete-after-watching.png'),
    fullPage: true,
  });
  await videos
    .getByLabel('Delete downloads', { exact: true })
    .selectOption('storage-limit');
  await expect.poll(() => policies[2].enabled).toBe(false);
  rejectNextVideoSave = true;
  await videos
    .getByLabel('Unpinned storage limit (GB)', { exact: true })
    .fill('200');
  await videos
    .getByLabel('Unpinned storage limit (GB)', { exact: true })
    .blur();
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toHaveValue('125');
  await expect(page.getByRole('alert')).toContainText('could not be saved');
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    await videos.scrollIntoViewIfNeeded();
    await expect(
      videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
    ).toBeVisible();
    expect(
      await page
        .locator('.workspace-scroll')
        .evaluate((e) => e.scrollWidth <= e.clientWidth),
    ).toBe(true);
    await page.screenshot({
      path: testInfo.outputPath(`auto-delete-${width}.png`),
      fullPage: true,
    });
  }
  await page
    .getByRole('navigation', { name: 'Settings navigation' })
    .getByRole('link', { name: 'Audit', exact: true })
    .click();
  await page
    .getByLabel('Audit view', { exact: true })
    .selectOption('scheduled');
  const queue = page.getByRole('region', { name: 'Scheduled deletions' });
  await expect(queue.locator('.setting-row')).toHaveText([
    /Arrival/,
    /Shared video/,
  ]);
  await expect(queue.getByText('2 items', { exact: true })).toBeVisible();
  const overdue = queue.locator('.setting-row').filter({ hasText: 'Arrival' });
  await expect(overdue).toContainText('Overdue since');
  await expect(overdue).toContainText(
    'Manager has a download queued for this title',
  );
  await expect(
    queue.locator('.setting-row').filter({ hasText: 'Shared video' }),
  ).toContainText('Scheduled for');
  await expect(
    queue.getByRole('button', { name: 'Cancel', exact: true }),
  ).toHaveCount(0);
  await queue
    .locator('.setting-row')
    .filter({ hasText: 'Shared video' })
    .getByRole('button', { name: 'Keep', exact: true })
    .click();
  await expect(queue.getByText('Shared video', { exact: true })).toHaveCount(0);
  page.once('dialog', (dialog) => dialog.dismiss());
  await queue.getByRole('button', { name: 'Delete now' }).click();
  await expect(queue.getByText('Arrival', { exact: true })).toBeVisible();
  page.once('dialog', (dialog) => dialog.accept());
  await queue.getByRole('button', { name: 'Delete now' }).click();
  await expect(queue.getByText('No scheduled deletions.')).toBeVisible();
  await page
    .getByLabel('Audit view', { exact: true })
    .selectOption('deletions');
  const history = page.getByRole('region', { name: 'Deletion history' });
  await expect(
    history.getByText(`2 of ${2 + olderOutcomes} items`, { exact: true }),
  ).toBeVisible();
  await expect(
    history.locator('.setting-row').filter({ hasText: 'Shared video' }),
  ).toContainText('Kept');
  await expect(
    history.locator('.setting-row').filter({ hasText: 'Arrival' }),
  ).toContainText('Deleted');
  await page.screenshot({
    path: testInfo.outputPath('audit-deletions.png'),
    fullPage: true,
  });
  await page
    .getByRole('navigation', { name: 'Settings navigation' })
    .getByRole('link', { name: 'Auto-delete', exact: true })
    .click();
  await expect(
    videos.getByLabel('Unpinned storage limit (GB)', { exact: true }),
  ).toHaveValue('125');
  expect(
    writes.filter((w) => w.domain === 'movies').at(-1)?.value.trigger_users,
  ).toEqual(['alice', 'bob']);
  expect(fixture.errors).toEqual([]);
});

test('auto-delete usage and server tools refresh from server events instead of polling', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'retention',
  });
  const events = await installServerEvents(page);
  let waiting = 1;
  let retentionReads = 0;
  await page.route('**/api/v1/admin/retention', (route) => {
    retentionReads++;
    return route.fulfill({
      json: {
        policies: [
          {
            domain: 'videos',
            enabled: false,
            grace_seconds: 86400,
            exclude_specials: true,
            trigger_users: [],
            storage_limit_bytes: 100_000_000_000,
          },
        ],
        users: [],
        video_usage: { unpinned_bytes: 0, pinned_bytes: 0, waiting },
      },
    });
  });
  let toolReads = 0;
  await page.route('**/api/v1/admin/tools', (route) => {
    toolReads++;
    return route.fulfill({ json: { items: [], supported: false } });
  });
  await page.clock.install();
  await page.goto('/');
  await expect.poll(events.connected).toBe(true);
  const usage = page.getByRole('status').filter({ hasText: 'waiting for' });
  await expect(usage).toContainText('1 download waiting');
  waiting = 2;
  events.send('online.download.changed');
  await expect(usage).toContainText('2 downloads waiting');
  // Every refresh so far came from an event; nothing polls.
  const reads = retentionReads;
  await page.clock.runFor(65_000);
  expect(retentionReads).toBe(reads);
  waiting = 0;
  events.send('retention.changed');
  await expect(usage).toHaveCount(0);

  await page
    .getByRole('navigation', { name: 'Settings navigation' })
    .getByRole('link', { name: 'Server', exact: true })
    .click();
  await expect(
    page.getByRole('region', { name: 'Server tools' }),
  ).toBeVisible();
  await expect.poll(() => toolReads).toBeGreaterThan(0);
  const tools = toolReads;
  await page.clock.runFor(35_000);
  expect(toolReads).toBe(tools);
  events.send('tools.changed');
  await expect.poll(() => toolReads).toBe(tools + 1);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('administration overview shows loading until health and sessions arrive and on refresh', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'server',
  });
  let releaseHealth: (() => void) | undefined;
  let releaseDevices: (() => void) | undefined;
  await page.route('**/api/v1/admin/operations', async (route) => {
    await new Promise<void>((resolve) => {
      releaseHealth = resolve;
    });
    await route.fallback();
  });
  await page.route('**/api/v1/admin/devices', async (route) => {
    await new Promise<void>((resolve) => {
      releaseDevices = resolve;
    });
    await route.fallback();
  });
  await page.goto('/');
  const overview = page.getByRole('region', {
    name: 'Administration overview',
  });
  const loading = overview.getByRole('status', {
    name: 'Loading administration overview',
  });
  await expect(loading).toBeVisible();
  await expect(overview).toHaveAttribute('aria-busy', 'true');
  await expect.poll(() => Boolean(releaseHealth)).toBe(true);
  releaseHealth!();
  await expect.poll(() => Boolean(releaseDevices)).toBe(true);
  await expect(loading).toBeVisible();
  await testInfo.attach('administration-loading', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  releaseDevices!();
  await expect(loading).toHaveCount(0);
  await expect(
    overview.getByRole('heading', { name: 'Storage', exact: true }),
  ).toBeVisible();
  releaseHealth = releaseDevices = undefined;
  await overview.getByRole('button', { name: 'Refresh health' }).click();
  await expect(loading).toBeVisible();
  await expect(
    overview.getByRole('heading', { name: 'Storage', exact: true }),
  ).toBeVisible();
  await expect.poll(() => Boolean(releaseHealth)).toBe(true);
  releaseHealth!();
  await expect.poll(() => Boolean(releaseDevices)).toBe(true);
  releaseDevices!();
  await expect(loading).toHaveCount(0);
  await expect(overview).toHaveAttribute('aria-busy', 'false');
  await testInfo.attach('administration-loaded', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('episode analysis saves responsive toggles, reverts a failed edit and persists across reloads', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'analysis',
  });
  let config = { local: true, external: false };
  let release: (() => void) | undefined;
  let fail = false;
  const writes: (typeof config)[] = [];
  await page.route('**/api/v1/admin/segments', async (route) => {
    if (route.request().method() === 'PUT') {
      writes.push(route.request().postDataJSON());
      if (writes.length === 1)
        await new Promise<void>((resolve) => {
          release = resolve;
        });
      if (fail)
        return route.fulfill({
          status: 503,
          json: { error: { message: 'Analysis settings unavailable' } },
        });
      config = route.request().postDataJSON();
      return route.fulfill({ json: { saved: true } });
    }
    return route.fulfill({ json: { config } });
  });
  await page.goto('/');
  const local = page.getByRole('switch', {
    name: 'Detect recurring intro and credit audio locally',
  });
  const external = page.getByRole('switch', {
    name: 'Fetch TheIntroDB timestamps for confirmed episode matches',
  });
  await expect(local).toBeEnabled();
  await expect(
    page.getByRole('button', { name: 'Save analysis settings' }),
  ).toHaveCount(0);
  await local.uncheck();
  await expect.poll(() => Boolean(release)).toBe(true);
  await expect(external).toBeEnabled();
  await external.check();
  release!();
  await expect.poll(() => config).toEqual({ local: false, external: true });
  await page.reload();
  await expect(local).not.toBeChecked();
  await expect(external).toBeChecked();
  fail = true;
  // The failed save can revert the switch before check() could see it change.
  await local.click();
  await expect(page.getByRole('alert')).toContainText(
    'Analysis settings unavailable',
  );
  await expect(local).not.toBeChecked();
  fail = false;
  await local.check();
  await expect.poll(() => config.local).toBe(true);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await testInfo.attach('episode-analysis-autosave', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('display preferences group account controls and clear cancelled avatar edits', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page);
  await page.goto('/');
  const preferences = page.getByRole('region', {
    name: 'Your display preferences',
    exact: true,
  });
  const input = preferences.getByLabel('Change profile picture');
  const avatar = input.locator('..');
  const timezone = preferences.getByLabel('Display timezone');
  await expect(timezone).toBeVisible();
  await expect(
    preferences.getByRole('group', { name: 'Theme', exact: true }),
  ).toBeVisible();
  await expect(
    preferences.getByRole('button', { name: 'Larger poster cards' }),
  ).toBeVisible();
  await expect(
    preferences.getByRole('switch', { name: 'Fade watched videos' }),
  ).toBeVisible();
  const avatarBounds = (await avatar.boundingBox())!;
  expect(avatarBounds.y + avatarBounds.height).toBeLessThan(
    (await timezone.boundingBox())!.y,
  );
  await expect(
    page.getByRole('heading', { name: 'Profile picture', exact: true }),
  ).toHaveCount(0);
  await expect(page.getByText('YOUR WORKSPACE', { exact: true })).toHaveCount(
    0,
  );
  expect(avatarBounds.width).toBeCloseTo(avatarBounds.height, 0);
  const overlay = avatar.locator('span[aria-hidden="true"]');
  await avatar.hover();
  await expect(overlay).toHaveCSS('opacity', '1');
  const chooser = page.waitForEvent('filechooser');
  await avatar.click();
  await chooser;
  // Playwright intercepts native dialogs. Deliver the browser's cancel event
  // while the pointer is still over the avatar and the input retains focus.
  await input.focus();
  await input.dispatchEvent('cancel');
  await expect(overlay).toHaveCSS('opacity', '0');
  await expect(overlay).toHaveCSS('transition-duration', '0s');
  await expect(input).not.toBeFocused();
  await page.mouse.move(10, 10);
  await avatar.hover();
  await expect(overlay).toHaveCSS('opacity', '1');
  await page.mouse.move(10, 10);
  await expect(overlay).toHaveCSS('opacity', '0');
  expect(fixture.errors).toEqual([]);
  await testInfo.attach('account-display-preferences', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('adaptive settings keep navigation and service management accessible from mobile to 4K', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, { role: 'admin' });
  await page.goto('/');
  const nav = page.getByRole('navigation', { name: 'Settings navigation' });
  const account = nav.getByRole('link', { name: 'Account', exact: true });
  await expect(account).toBeVisible();
  await expect(nav.getByText('Personal', { exact: true })).toBeVisible();
  await expect(nav.getByText('Administration', { exact: true })).toBeVisible();
  await expect(
    page.getByRole('heading', { name: 'Appearance', exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByText('Use the server default or choose your own timezone', {
      exact: false,
    }),
  ).toHaveCount(0);
  await nav.getByRole('link', { name: 'Media services', exact: true }).click();
  const strip = page.getByRole('navigation', { name: 'Select service' });
  await expect(strip).toBeVisible();
  await expect(strip.getByRole('link').first()).toHaveAccessibleName('Seerr');
  await expect(strip.getByRole('link').nth(1)).toHaveAccessibleName(
    'Recyclarr',
  );
  await strip.getByRole('link', { name: 'Radarr', exact: true }).click();
  for (const size of [
    { width: 3840, height: 2160 },
    { width: 1440, height: 1000 },
    { width: 960, height: 800 },
    { width: 390, height: 844 },
  ]) {
    await page.setViewportSize(size);
    for (const button of await nav.getByRole('link').all()) {
      const box = (await button.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(size.width);
    }
    expect(
      await strip.evaluate((node) => node.scrollWidth <= node.clientWidth),
    ).toBe(true);
    const rail = page.getByRole('complementary', { name: 'Service controls' });
    await expect(
      rail.getByRole('button', { name: 'Restart', exact: true }),
    ).toBeVisible();
    const title = (await rail
      .getByRole('heading', { name: 'Radarr', exact: true })
      .boundingBox())!;
    const restart = (await rail
      .getByRole('button', { name: 'Restart', exact: true })
      .boundingBox())!;
    expect(restart.y - title.y).toBeLessThan(220);
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await page.screenshot({
      path: testInfo.outputPath(`adaptive-services-${size.width}.png`),
      fullPage: true,
    });
  }
  await expect(page.locator('.services-footer')).toHaveCount(0);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('service labels stay inside their tabs across the sidebar breakpoint', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'services',
    stackProvisionState: 'blocked',
  });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  const strip = page.getByRole('navigation', { name: 'Select service' });
  await expect(strip.getByText('Setup blocked', { exact: true })).toBeVisible();
  for (const width of [720, 721, 1440, 3840, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    for (const collapsed of width > 720 ? [false, true] : [true]) {
      if (width > 720) {
        const toggle = page.getByRole('button', {
          name: collapsed ? 'Collapse sidebar' : 'Expand sidebar',
          exact: true,
        });
        if (await toggle.isVisible()) await toggle.click();
        await expect(
          page.getByRole('button', {
            name: collapsed ? 'Expand sidebar' : 'Collapse sidebar',
            exact: true,
          }),
        ).toBeVisible();
      }
      await strip.scrollIntoViewIfNeeded();
      await expect(strip.getByRole('link')).toHaveCount(8);
      await page.screenshot({
        path: testInfo.outputPath(
          `service-tabs-${width}-${collapsed ? 'collapsed' : 'expanded'}.png`,
        ),
      });
      await expect
        .poll(
          async () =>
            strip.getByRole('link').evaluateAll((buttons) =>
              buttons.flatMap((button) => {
                const bounds = button.getBoundingClientRect();
                const issues: string[] = [];
                if (button.scrollWidth > button.clientWidth + 1)
                  issues.push(`${button.ariaLabel}: tab overflow`);
                for (const content of button.querySelectorAll(
                  'img, strong, .service-status',
                )) {
                  const box = content.getBoundingClientRect();
                  if (
                    box.left < bounds.left ||
                    box.right > bounds.right ||
                    box.top < bounds.top ||
                    box.bottom > bounds.bottom
                  ) {
                    issues.push(`${button.ariaLabel}: content outside tab`);
                  }
                }
                return issues;
              }),
            ),
          {
            message: `Service tabs at ${width}px with sidebar ${collapsed ? 'collapsed' : 'expanded'}`,
          },
        )
        .toEqual([]);
      expect(
        await strip.evaluate((node) => node.scrollWidth <= node.clientWidth),
      ).toBe(true);
      expect(
        await page
          .locator('.workspace-scroll')
          .evaluate((node) => node.scrollWidth <= node.clientWidth),
      ).toBe(true);
    }
  }
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

const fixtureJob = (id: string, fields: Record<string, unknown> = {}) => ({
  id,
  kind: 'library.scan',
  action: null,
  state: 'complete',
  attempts: 1,
  error: null,
  created_at: 1789984800,
  available_at: 1789984800,
  started_at: 1789984802,
  completed_at: 1789984871,
  target: 'Movies',
  service: null,
  automatic: null,
  actor: null,
  ...fields,
});

test('job failures stay on top of background jobs until dismissed', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'jobs',
  });
  const failed = fixtureJob('failed', {
    kind: 'service.update',
    action: 'activate',
    state: 'failed',
    service: 'sonarr',
    target: null,
    created_at: 1789898400,
    available_at: 1789898400,
    started_at: 1789898400,
    completed_at: 1789898608,
    error: 'Image registry rate limit exceeded',
  });
  let dismissed = false;
  await page.route('**/api/v1/admin/jobs?*', (route) =>
    route.fulfill({
      json: {
        items: [
          fixtureJob('newest', { target: 'Newest library' }),
          fixtureJob('old-failure', {
            kind: 'metadata.refresh',
            state: 'failed',
            target: 'Old failure',
            created_at: 1789900000,
          }),
          failed,
        ],
        pinned: dismissed ? [] : [failed],
        totals: { running: 0, queued: 0, failed: 2, complete: 1 },
      },
    }),
  );
  await page.route('**/api/v1/me/attention**', (route) => {
    if (route.request().method() === 'PUT') {
      dismissed = true;
      return route.fulfill({ json: { saved: true } });
    }
    return route.fulfill({
      json: {
        items: dismissed
          ? []
          : [
              {
                id: 'job:failed',
                severity: 'error',
                message: 'A background job failed.',
                target: 'jobs',
                resource: 'failed',
                revision: '1:1',
                dismissible: true,
                media_ids: [],
              },
            ],
        activity: [],
      },
    });
  });
  await page.goto('/');
  const table = page.getByRole('table', { name: 'Background jobs' });
  await expect(
    table.getByRole('columnheader', { name: /job/ }).first(),
  ).toContainText('Needs attention');
  const failure = table
    .locator('tbody')
    .filter({ hasText: 'Image registry rate limit exceeded' });
  await expect(failure).toHaveCount(1);
  await expect(failure).toContainText('Update service');
  await expect(failure).toContainText('Sonarr');
  await expect(failure).toContainText('3 m 28 s');
  // The other failure was already dismissed, so it only appears in the history.
  await expect(
    table
      .locator('tbody')
      .filter({ hasText: 'Old failure' })
      .getByRole('button', { name: 'Dismiss', exact: true }),
  ).toHaveCount(0);
  await failure.getByRole('button', { name: 'Dismiss', exact: true }).click();
  await expect(table.getByText('Needs attention')).toHaveCount(0);
  await expect(failure).toHaveCount(1);
  await expect(
    failure.getByRole('button', { name: 'Dismiss', exact: true }),
  ).toHaveCount(0);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('job filters reach the server and details show every timestamp', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'jobs',
  });
  const queries: URL[] = [];
  let olderState = 'running';
  await page.route('**/api/v1/admin/jobs*', (route) => {
    const url = new URL(route.request().url());
    queries.push(url);
    const older = Number(url.searchParams.get('limit')) > 100;
    const state = url.searchParams.get('state');
    const hidden = url.searchParams.get('hide_automatic') === 'true';
    const items = [
      fixtureJob('running', {
        state: 'running',
        target: 'Shows',
        completed_at: null,
      }),
      fixtureJob('queued', {
        kind: 'recyclarr.sync',
        state: 'queued',
        service: 'recyclarr',
        target: null,
        started_at: null,
        completed_at: null,
        automatic: true,
      }),
      fixtureJob('complete', {
        target: 'Completed library',
        attempts: 2,
        automatic: false,
        actor: 'Alex',
      }),
      ...(hidden
        ? []
        : [
            fixtureJob('automatic', {
              kind: 'metadata.refresh',
              target: 'Automatic title',
              automatic: true,
            }),
          ]),
      ...(older
        ? [
            fixtureJob('older', {
              state: olderState,
              target: 'Older library',
              created_at: 1789884000,
            }),
          ]
        : []),
    ];
    const shown = items.filter((job) => !state || job.state === state);
    return route.fulfill({
      json: {
        items: shown,
        pinned: shown.filter(
          (job) =>
            ['running', 'queued'].includes(job.state) && job.id !== 'older',
        ),
        totals: { running: 1, queued: 1, failed: 0, complete: hidden ? 2 : 3 },
      },
    });
  });
  await page.goto('/');
  const table = page.getByRole('table', { name: 'Background jobs' });
  await expect(table.getByText('In progress')).toBeVisible();
  await expect(table.getByText('Completed library')).toBeVisible();
  // Automatic refreshes start hidden.
  expect(queries.at(-1)?.searchParams.get('hide_automatic')).toBe('true');
  await expect(table.getByText('Automatic title')).toHaveCount(0);

  const complete = table
    .locator('tbody')
    .filter({ hasText: 'Completed library' });
  await complete.getByRole('button', { name: 'Scan library' }).click();
  for (const label of ['Queued', 'Started', 'Finished', 'Waited', 'Ran for']) {
    await expect(complete.getByText(label, { exact: true })).toBeVisible();
  }
  await expect(complete.getByText('1 m 9 s').first()).toBeVisible();
  await expect(complete.getByText('Alex', { exact: true })).toBeVisible();
  await expect(complete.getByText('complete', { exact: true })).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath('job-details.png'),
    fullPage: true,
  });

  // Older jobs add to the list and keep the filters.
  await page.getByRole('button', { name: 'Load older jobs' }).click();
  const older = table.locator('tbody').filter({ hasText: 'Older library' });
  await expect(older.getByText('Running')).toBeVisible();
  await expect(table.getByText('Completed library')).toBeVisible();
  expect(queries.at(-1)?.searchParams.get('limit')).toBe('103');
  expect(queries.at(-1)?.searchParams.has('since')).toBe(false);
  expect(queries.at(-1)?.searchParams.get('hide_automatic')).toBe('true');
  await expect(
    page.getByRole('button', { name: 'Load older jobs' }),
  ).toHaveCount(0);

  // A refresh rereads down to the oldest job shown, so none goes stale or drops off.
  olderState = 'complete';
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(older.getByText('Completed')).toBeVisible();
  expect(queries.at(-1)?.searchParams.get('limit')).toBe('103');
  expect(queries.at(-1)?.searchParams.get('since')).toBe('1789884000');

  // A new filter starts over from the newest jobs.
  await page.getByLabel('Job type', { exact: true }).selectOption({
    label: 'Sync Recyclarr',
  });
  await expect
    .poll(() => queries.at(-1)?.searchParams.get('kind'))
    .toBe('recyclarr.sync');
  expect(queries.at(-1)?.searchParams.has('limit')).toBe(false);
  expect(queries.at(-1)?.searchParams.has('since')).toBe(false);
  await page.getByLabel('Job type', { exact: true }).selectOption('');

  await page
    .getByRole('group', { name: 'Job state' })
    .getByRole('button', { name: 'Completed 2' })
    .click();
  await expect
    .poll(() => queries.at(-1)?.searchParams.get('state'))
    .toBe('complete');
  await expect(table.getByText('In progress')).toHaveCount(0);
  await expect(table.getByText('Completed library')).toBeVisible();

  await page.getByRole('switch', { name: /Show automatic/ }).check();
  await expect(table.getByText('Automatic title')).toBeVisible();
  expect(queries.at(-1)?.searchParams.has('hide_automatic')).toBe(false);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

const analyzedEpisode = (
  media_id: string,
  fields: Record<string, unknown> = {},
) => ({
  media_id,
  file_id: `${media_id}-file`,
  title: `Tulsa King · ${media_id}`,
  status: 'found',
  error: null,
  analyzed_at: 1789984800,
  segments: [] as { kind: string; start: number; end: number }[],
  ...fields,
});

test('episode analysis shows what was found, per show and per episode', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'analysis',
  });
  const queries: URL[] = [];
  let runningStatus = 'running';
  const coverage = {
    episodes: 4,
    intro: 1,
    credits: 1,
    nothing: 1,
    failed: 1,
    waiting: 1,
  };
  await page.route('**/api/v1/admin/segments', (route) =>
    route.fulfill({ json: { config: { local: true, external: false } } }),
  );
  await page.route('**/api/v1/admin/segments/analysis*', (route) => {
    const url = new URL(route.request().url());
    queries.push(url);
    const status = url.searchParams.get('status');
    const items = [
      analyzedEpisode('S04E01', {
        status: runningStatus,
        analyzed_at: null,
      }),
      analyzedEpisode('S04E02', {
        status: 'failed',
        error: 'Audio analysis timed out',
      }),
      analyzedEpisode('S04E03', {
        segments: [
          { kind: 'Recap', start: 0, end: 48 },
          { kind: 'Intro', start: 127, end: 188 },
          { kind: 'Credits', start: 2410, end: 2470 },
          { kind: 'Credits', start: 2500, end: 3700 },
        ],
      }),
      ...(Number(url.searchParams.get('limit')) > 100
        ? [analyzedEpisode('S04E04', { status: 'nothing' })]
        : []),
    ];
    return route.fulfill({
      json: {
        items: items.filter(
          (item) =>
            !status ||
            item.status === status ||
            (status === 'waiting' && item.status === 'running'),
        ),
        shows: [
          { id: 'tulsa', title: 'Tulsa King', ...coverage },
          ...Array.from({ length: 11 }, (_, index) => ({
            id: `other-${index}`,
            title: `Other show ${index}`,
            ...coverage,
            nothing: 0,
          })),
        ],
        totals: { ...coverage, episodes: 48, intro: 12 },
      },
    });
  });
  await page.goto('/');

  await expect(
    page.getByText('48 episodes · 12 intros · 1 credit · 1 nothing found'),
  ).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Refresh analysis' }),
  ).toHaveCount(0);

  const shows = page.getByRole('table', { name: 'Coverage by show' });
  await expect(shows.getByRole('row')).toHaveCount(11);
  await page.getByRole('button', { name: 'Show all 12 shows' }).click();
  await expect(shows.getByRole('row')).toHaveCount(13);

  const episodes = page.getByRole('table', { name: 'Analyzed episodes' });
  const found = episodes.getByRole('row', { name: /S04E03/ });
  await expect(found.getByText('2:07–3:08')).toBeVisible();
  await expect(found.getByText('40:10–41:10')).toBeVisible();
  await expect(found.getByText('Recap 0:00–0:48')).toBeVisible();
  await expect(found.getByText('Found', { exact: true })).toBeVisible();
  await expect(found.getByRole('link', { name: /S04E03/ })).toHaveAttribute(
    'href',
    '#library/shows/S04E03',
  );
  const failed = episodes.getByRole('row', { name: /S04E02/ });
  await expect(failed.getByText('Audio analysis timed out')).toBeVisible();

  // Showing more keeps the filters, and a refresh rereads every listed episode.
  await page.getByRole('button', { name: 'Show more episodes' }).click();
  await expect(episodes.getByRole('row', { name: /S04E04/ })).toBeVisible();
  await expect(
    episodes
      .getByRole('row', { name: /S04E04/ })
      .getByText('Nothing found', { exact: true }),
  ).toBeVisible();
  expect(queries.at(-1)?.searchParams.get('limit')).toBe('103');
  const running = episodes.getByRole('row', { name: /S04E01/ });
  await expect(running.getByText('Analyzing')).toBeVisible();
  runningStatus = 'found';
  await page.evaluate(() => window.dispatchEvent(new Event('online')));
  await expect(running.getByText('Found', { exact: true })).toBeVisible();
  expect(queries.at(-1)?.searchParams.get('limit')).toBe('103');

  // A show narrows the episodes and the counts, and pressing it again clears it.
  const choices = page.getByRole('group', { name: 'Episode status' });
  await shows.getByRole('button', { name: 'Tulsa King' }).click();
  await expect
    .poll(() => queries.at(-1)?.searchParams.get('show'))
    .toBe('tulsa');
  expect(queries.at(-1)?.searchParams.has('limit')).toBe(false);
  await expect(choices.getByRole('button', { name: 'All 4' })).toBeVisible();
  await expect(page.getByLabel('Show', { exact: true })).toHaveValue('tulsa');
  await shows.getByRole('button', { name: 'Tulsa King' }).click();
  await expect.poll(() => queries.at(-1)?.searchParams.has('show')).toBe(false);
  await expect(choices.getByRole('button', { name: 'All 48' })).toBeVisible();

  await choices.getByRole('button', { name: 'Failed 1' }).click();
  await expect
    .poll(() => queries.at(-1)?.searchParams.get('status'))
    .toBe('failed');
  await expect(episodes.getByRole('row', { name: /S04E02/ })).toBeVisible();
  await expect(episodes.getByRole('row', { name: /S04E03/ })).toHaveCount(0);
  await choices.getByRole('button', { name: 'All 48' }).click();

  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(episodes.getByRole('link', { name: /S04E03/ })).toBeVisible();
    // However many times an episode has, its cells and status stay on screen.
    expect(
      await episodes.evaluate((table) => {
        const right = table.getBoundingClientRect().right;
        return [...table.querySelectorAll('tbody td')].filter(
          (cell) => cell.getBoundingClientRect().right > right + 1,
        ).length;
      }),
    ).toBe(0);
    for (const table of [shows, episodes])
      expect(
        await table.evaluate(
          (element) => element.scrollWidth <= element.clientWidth + 1,
        ),
      ).toBe(true);
    expect(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <=
          document.documentElement.clientWidth,
      ),
    ).toBe(true);
    await shows.screenshot({
      path: testInfo.outputPath(`analysis-shows-${width}.png`),
    });
    await episodes.screenshot({
      path: testInfo.outputPath(`analysis-episodes-${width}.png`),
    });
  }
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('audit filters preserve real actions and older-page queries', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'jobs',
  });
  const queries: URL[] = [];
  await page.route('**/api/v1/admin/audit?*', (route) => {
    const url = new URL(route.request().url());
    queries.push(url);
    const older = url.searchParams.has('before');
    return route.fulfill({
      json: {
        actors: [
          { id: 'layout-fixture', username: 'Layout viewer' },
          { id: 'system', username: 'System' },
          { id: 'deleted', username: 'Deleted user' },
        ],
        actions: [
          'auth.passkey.added',
          'session.revoke',
          'settings.update',
          'tools.activated',
          'user.create',
        ],
        items:
          url.searchParams.get('action') === 'user.create'
            ? []
            : [
                {
                  id: older ? 1 : 4,
                  action: 'settings.update',
                  actor_id: 'layout-fixture',
                  actor: 'Layout viewer',
                  target: older ? 'Older server change' : 'Server',
                  created_at: 1789984800,
                },
                ...(older
                  ? []
                  : [
                      {
                        id: 3,
                        action: 'tools.activated',
                        actor_id: null,
                        actor: null,
                        target: 'generation-1',
                        created_at: 1789984700,
                      },
                      {
                        id: 2,
                        action: 'session.revoke',
                        actor_id: 'removed-user',
                        actor: null,
                        target: 'session-1',
                        created_at: 1789898400,
                      },
                    ]),
              ],
        next_before: older ? null : 2,
      },
    });
  });
  await page.goto('/');
  await page
    .getByRole('navigation', { name: 'Settings navigation' })
    .getByRole('link', { name: 'Audit', exact: true })
    .click();
  const activity = page.getByRole('table', {
    name: 'Administrative activity',
  });
  // Entries are grouped under one header row per day in the user timezone.
  await expect(
    activity.getByRole('columnheader', { name: /^\w+day, September \d+/ }),
  ).toHaveCount(2);
  await expect(
    activity.getByRole('row').filter({ hasText: 'Updated server settings' }),
  ).toContainText('Layout viewer');
  await expect(
    activity.getByRole('row').filter({ hasText: 'Activated tools' }),
  ).toContainText('System');
  await expect(
    activity.getByRole('row').filter({ hasText: 'Revoked a session' }),
  ).toContainText('Deleted user');
  // Phones stack each entry instead of scrolling the table sideways.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(
    activity.getByRole('row').filter({ hasText: 'Revoked a session' }),
  ).toBeVisible();
  expect(
    await activity.evaluate(
      (table) =>
        table.scrollWidth <= table.clientWidth &&
        document.documentElement.scrollWidth <=
          document.documentElement.clientWidth,
    ),
  ).toBe(true);
  await activity.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: testInfo.outputPath('audit-activity-phone.png'),
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  const categories = page.getByRole('group', { name: 'Audit category' });
  await categories.getByRole('button', { name: 'Security' }).click();
  await expect
    .poll(() => queries.at(-1)?.searchParams.get('action'))
    .toBe('auth.passkey.added,session.revoke');
  await expect(
    page
      .getByLabel('Audit action', { exact: true })
      .getByRole('option', { name: 'Updated server settings' }),
  ).toHaveCount(0);
  await page.screenshot({
    path: testInfo.outputPath('audit-activity-table.png'),
    fullPage: true,
  });
  await categories.getByRole('button', { name: 'All' }).click();
  await expect
    .poll(() => queries.at(-1)?.searchParams.has('action'))
    .toBe(false);
  await page
    .getByLabel('Audit user', { exact: true })
    .selectOption('layout-fixture');
  await page
    .getByLabel('Audit action', { exact: true })
    .selectOption('settings.update');
  await page.getByRole('button', { name: 'Load older activity' }).click();
  await expect(
    page.getByText('Older server change', { exact: true }),
  ).toBeVisible();
  expect(queries.at(-1)?.searchParams.get('user')).toBe('layout-fixture');
  expect(queries.at(-1)?.searchParams.get('action')).toBe('settings.update');
  expect(queries.at(-1)?.searchParams.get('before')).toBe('2');
  await page
    .getByLabel('Audit action', { exact: true })
    .selectOption('user.create');
  await expect(
    page.getByText('No activity matches these filters.'),
  ).toBeVisible();
  expect(queries.at(-1)?.searchParams.has('before')).toBe(false);
  await page.screenshot({
    path: testInfo.outputPath('filtered-audit.png'),
    fullPage: true,
  });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('settings sections adapt without hiding controls or stretching fields', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, { role: 'admin' });
  const responses: Record<string, unknown> = {
    '/admin/segments': { config: { local: true, external: false } },
    '/admin/backups': {
      items: [],
      destination: '/backups',
      policy: { policy: 'manual', retain: 7, format: 'encrypted' },
      passphrase_saved: false,
      automatic: null,
      window: { start: 3, end: 5 },
      timezone: 'UTC',
    },
    '/admin/retention': {
      policies: ['movies', 'shows'].map((domain) => ({
        domain,
        enabled: false,
        grace_seconds: 172800,
        exclude_specials: true,
        trigger_users: [],
      })),
      users: [{ id: 'layout-fixture', username: 'Layout viewer' }],
      roots: [],
    },
    '/admin/audit': { items: [], actors: [], actions: [], next_before: null },
  };
  await page.route('**/api/v1/**', (route) => {
    const path = new URL(route.request().url()).pathname.slice(
      '/api/v1'.length,
    );
    return path in responses
      ? route.fulfill({ json: responses[path] })
      : route.fallback();
  });
  await page.goto('/');
  const nav = page.getByRole('navigation', { name: 'Settings navigation' });
  await page
    .getByRole('searchbox', { name: 'Find a setting' })
    .fill('grace period');
  await nav.getByRole('link', { name: 'Auto-delete', exact: true }).click();
  await expect(
    page.getByRole('searchbox', { name: 'Find a setting' }),
  ).toHaveValue('');
  for (const viewport of [
    { width: 1440, height: 1000, theme: 'Light theme' },
    { width: 390, height: 844, theme: 'Dark theme' },
    { width: 3840, height: 2160, theme: 'Dark theme' },
  ]) {
    await page.setViewportSize({
      width: viewport.width,
      height: viewport.height,
    });
    await nav.getByRole('link', { name: 'Account', exact: true }).click();
    await page
      .getByRole('button', { name: viewport.theme, exact: true })
      .click();
    for (const name of [
      'Account',
      'Playback',
      'Server',
      'Episode analysis',
      'Auto-delete',
      'Backups',
      'Users',
      'Jobs',
      'Audit',
    ]) {
      await nav.getByRole('link', { name, exact: true }).click();
      await expect(page.locator('.settings-header > h1')).toHaveText(name);
      await expect(
        page
          .locator(
            '.settings-content .panel, .settings-content .settings-section',
          )
          .first(),
      ).toBeVisible();
      if (name === 'Auto-delete')
        await expect(
          page.getByRole('group', { name: 'Movies', exact: true }),
        ).toBeVisible();
      await page.locator('.workspace-scroll').evaluate((node) => {
        node.scrollTop = 0;
      });
      expect(
        await page
          .locator('.workspace-scroll')
          .evaluate((node) => node.scrollWidth <= node.clientWidth),
      ).toBe(true);

      expect(
        await page
          .locator('.settings-content select')
          .evaluateAll((nodes) =>
            nodes.every((node) => node.getBoundingClientRect().width <= 289),
          ),
      ).toBe(true);
      await page.screenshot({
        path: testInfo.outputPath(
          `${name.toLowerCase().replaceAll(' ', '-')}-${viewport.width}.png`,
        ),
        fullPage: true,
      });
      if (viewport.width === 390) {
        await page.locator('.settings-header > h1').scrollIntoViewIfNeeded();
        await page.screenshot({
          path: testInfo.outputPath(
            `${name.toLowerCase().replaceAll(' ', '-')}-390-content.png`,
          ),
          fullPage: true,
        });
      }
    }
  }
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('settings search shows the matching cards of every page, best match first', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, { role: 'admin' });
  await page.goto('/');
  const nav = page.getByRole('navigation', { name: 'Settings navigation' });
  const search = page.getByRole('searchbox', { name: 'Find a setting' });
  const title = page.locator('.settings-header > h1');
  await expect(title).toHaveText('Account');

  await search.fill('subtitles');
  await expect(title).toHaveText('Search results');
  const playback = page.getByRole('region', { name: 'Playback results' });
  const services = page.getByRole('region', {
    name: 'Media services results',
  });
  await expect(
    playback.getByRole('heading', { name: 'Subtitles', exact: true }),
  ).toBeVisible();
  await expect(
    playback.getByRole('combobox', { name: 'Subtitles', exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole('heading', { name: 'Video and audio' }),
  ).toBeHidden();
  await expect(
    page.getByRole('heading', { name: 'Intro and credit skipping' }),
  ).toBeHidden();
  await expect(services.getByRole('link', { name: /^Bazarr/ })).toHaveAttribute(
    'href',
    '#admin/services/bazarr',
  );
  expect((await playback.boundingBox())!.y).toBeLessThan(
    (await services.boundingBox())!.y,
  );
  await expect(nav.getByRole('link')).toHaveCount(2);
  await expect(
    nav.getByRole('link', { name: 'Playback', exact: true }),
  ).toBeVisible();
  await expect(
    nav.getByRole('link', { name: 'Media services', exact: true }),
  ).toBeVisible();
  await testInfo.attach('settings-search-results', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });

  await search.fill('zzzz');
  await expect(
    page.getByRole('status').filter({ hasText: 'No matching settings' }),
  ).toBeVisible();
  await search.press('Escape');
  await expect(search).toHaveValue('');
  await expect(title).toHaveText('Account');

  await search.fill('subtitles');
  await expect(search).toHaveAttribute(
    'placeholder',
    'Find a setting (Ctrl+K)',
  );
  await search.blur();
  await page.keyboard.press('Control+K');
  await expect(search).toBeFocused();
  expect(
    await search.evaluate((input: HTMLInputElement) => [
      input.selectionStart,
      input.selectionEnd,
    ]),
  ).toEqual([0, 'subtitles'.length]);
  await playback.getByRole('link', { name: 'Playback', exact: true }).click();
  await expect(title).toHaveText('Playback');
  await expect(search).toHaveValue('');
  await expect(
    page.getByRole('heading', { name: 'Video and audio' }),
  ).toBeVisible();
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

for (const admin of [false, true]) {
  test(`unconfigured online accounts show ${admin ? 'an administrator setup link' : 'guidance for members'}`, async ({
    page,
  }) => {
    const fixture = await installUiFixture(page, {
      role: admin ? 'admin' : 'user',
      settingsSection: 'online',
    });
    await page.route('**/api/v1/**', async (route) => {
      const path = new URL(route.request().url()).pathname.replace(
        '/api/v1',
        '',
      );
      if (path === '/online/youtube' || path === '/online/twitch')
        return route.fulfill({
          json: {
            configured: false,
            linking_available: true,
            account: { status: 'disconnected' },
          },
        });
      if (path === '/online/kick')
        return route.fulfill({
          json: { configured: false, connected: false, items: [] },
        });
      if (path.startsWith('/admin/online'))
        return route.fulfill({
          json: {
            configured: false,
            google_configured: false,
            youtube_downloads: false,
            youtube_daily_quota: 10000,
            youtube_network: 'auto',
            youtube_download_quality: 'best',
            youtube_video_codecs: ['av1', 'vp9', 'h264'],
            youtube_network_status: {
              ipv4: 'working',
              ipv6: 'working',
              current: 'ipv4',
            },
            quota: { used: 0, blocked: false },
          },
        });
      return route.fallback();
    });
    await page.goto('/');
    const text =
      'Connections unavailable until an administrator sets up the provider applications.';
    const notice = page.getByText(text, { exact: true });
    await expect(notice).toBeVisible();
    const rail = notice.locator('xpath=ancestor-or-self::*[@data-tone][1]');
    await expect(rail).toHaveCSS('border-left-width', '3px');
    await expect(
      page.getByRole('button', { name: 'Connect YouTube', exact: true }),
    ).toBeDisabled();
    if (admin) {
      await page.getByRole('link', { name: text }).click();
      await expect(
        page.getByRole('heading', { name: 'YouTube', exact: true }),
      ).toBeVisible();
      await expect(
        page
          .getByRole('navigation', { name: 'Settings navigation' })
          .getByRole('link', { name: 'Provider applications' }),
      ).toHaveAttribute('aria-current', 'page');
    } else {
      await expect(page.getByRole('link', { name: text })).toHaveCount(0);
      await page.screenshot({
        path: 'test-results/online-accounts-guidance.png',
        fullPage: true,
      });
    }
    expect(fixture.errors).toEqual([]);
    expect(fixture.unexpected).toEqual([]);
  });
}

test('administrator setup is centered and accepts an eight-character password', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, { signedIn: false });
  let submitted: unknown;
  await page.route('**/api/v1/setup', async (route) => {
    if (route.request().method() === 'POST') {
      submitted = route.request().postDataJSON();
      return route.fulfill({
        json: {
          user: {
            id: 'layout-fixture',
            username: 'admin',
            role: 'admin',
            timezone: 'UTC',
          },
        },
      });
    }
    return route.fulfill({ json: { setup_required: true } });
  });
  await page.goto('/');
  await expect(
    page.getByRole('heading', { name: 'Welcome to Thelxinoe' }),
  ).toBeVisible();
  for (const viewport of [
    { width: 1440, height: 1000 },
    { width: 390, height: 844 },
  ]) {
    await page.setViewportSize(viewport);
    const card = (await page.locator('.auth-card').boundingBox())!;
    expect(
      Math.abs(card.x + card.width / 2 - viewport.width / 2),
    ).toBeLessThanOrEqual(1);
    expect(
      Math.abs(card.y + card.height / 2 - viewport.height / 2),
    ).toBeLessThanOrEqual(1);
    await page.screenshot({
      path: `test-results/setup-centered-${viewport.width}.png`,
      fullPage: true,
    });
  }
  await page.getByLabel('Username', { exact: true }).fill('admin');
  await page.getByLabel('Password', { exact: true }).fill('12345678');
  await page.getByLabel('Confirm password', { exact: true }).fill('12345678');
  await page.getByRole('button', { name: 'Create your server' }).click();
  await expect
    .poll(() => submitted)
    .toEqual({
      username: 'admin',
      password: '12345678',
      timezone: expect.any(String),
    });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('backup restore selects every Owned service and explains held services', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'backups',
  });
  const restores: { components?: string[] }[] = [];
  const backup = {
    id: '11111111-1111-1111-1111-111111111111',
    stage: 'complete',
    created_at: 1760000000,
    error: null,
    archive: '11111111-1111-1111-1111-111111111111.age',
    components: [
      { key: 'server', kind: 'server', name: 'thelxinoe-server' },
      { key: 'prowlarr-id', kind: 'prowlarr', name: 'prowlarr-x' },
      { key: 'radarr-id', kind: 'radarr', name: 'radarr' },
    ],
    excluded: [
      {
        key: 'sonarr-id',
        kind: 'sonarr',
        name: 'sonarr',
        reason:
          'Its ownership transfer holds it; back it up after the transfer completes',
      },
    ],
  };
  await page.route('**/api/v1/admin/backups**', (route) => {
    if (route.request().method() !== 'POST')
      return route.fulfill({
        json: {
          items: [backup],
          destination: '/backups',
          policy: { policy: 'manual', retain: 7, format: 'encrypted' },
          passphrase_saved: false,
          automatic: null,
          window: { start: 3, end: 5 },
          timezone: 'UTC',
        },
      });
    restores.push(route.request().postDataJSON());
    return route.fulfill({ json: { ...backup, stage: 'restore-queued' } });
  });
  await page.goto('/');
  await expect(
    page.getByText('Not included: Sonarr. Its ownership transfer holds it'),
  ).toBeVisible();
  await page
    .getByRole('switch', {
      name: 'I understand that services will temporarily stop.',
    })
    .check();
  const restore = async () => {
    await page.getByRole('button', { name: 'Restore this backup' }).click();
    await page
      .getByLabel('Backup passphrase')
      .fill('restore selection passphrase');
    await page.getByLabel('Type RESTORE to confirm').fill('RESTORE');
  };
  const option = (name: string) =>
    page.getByRole('switch', { name, exact: true });
  await restore();
  for (const name of ['Thelxinoe server', 'Prowlarr', 'Radarr'])
    await expect(option(name)).toBeChecked();
  await page.getByRole('button', { name: 'Restore selected state' }).click();
  await expect.poll(() => restores.length).toBe(1);
  expect(restores[0].components).toEqual([
    'server',
    'prowlarr-id',
    'radarr-id',
  ]);
  await restore();
  await option('Thelxinoe server').uncheck();
  await option('Prowlarr').uncheck();
  await page.getByRole('button', { name: 'Restore selected state' }).click();
  await expect.poll(() => restores.length).toBe(2);
  expect(restores[1].components).toEqual(['radarr-id']);
  await restore();
  for (const name of ['Thelxinoe server', 'Prowlarr', 'Radarr'])
    await option(name).uncheck();
  await expect(
    page.getByRole('button', { name: 'Restore selected state' }),
  ).toBeDisabled();
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('backup archives fit the settings column and keep Restore on screen at every width', async ({
  page,
}, testInfo) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'backups',
  });
  await page.route('**/api/v1/admin/backups**', (route) =>
    route.fulfill({
      json: {
        items: [
          {
            id: '33333333-3333-3333-3333-333333333333',
            stage: 'complete',
            created_at: 1760000000,
            error: null,
            archive: '33333333-3333-3333-3333-333333333333.age',
            automatic: true,
          },
        ],
        destination: '/backups',
        policy: { policy: 'manual', retain: 7, format: 'encrypted' },
        passphrase_saved: false,
        automatic: null,
        window: { start: 3, end: 5 },
        timezone: 'UTC',
      },
    }),
  );
  await page.goto('/');
  const card = page.getByRole('region', { name: 'Backup archives' });
  const restore = card.getByRole('button', { name: 'Restore this backup' });
  const remove = card.getByRole('button', { name: 'Delete this backup' });
  // Below the width every column needs, each archive stacks without headers.
  for (const [width, stacked] of [
    [390, true],
    [1024, true],
    [1440, false],
  ] as const) {
    await page.setViewportSize({ width, height: 900 });
    await restore.scrollIntoViewIfNeeded();
    await expect(
      card.getByRole('columnheader', { name: 'File', exact: true }),
    ).toBeVisible({ visible: !stacked });
    expect(
      await card.evaluate(
        (node) =>
          node.querySelector('table')!.getBoundingClientRect().right <=
          node.getBoundingClientRect().right,
      ),
    ).toBe(true);
    for (const button of [restore, remove]) {
      const bounds = (await button.boundingBox())!;
      expect(bounds.x + bounds.width).toBeLessThanOrEqual(width);
    }
    await testInfo.attach(`backup-archives-${width}`, {
      body: await card.screenshot(),
      contentType: 'image/png',
    });
  }
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('finished backups can be deleted after confirmation', async ({ page }) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'backups',
  });
  const backup = (n: number, stage: string) => ({
    id: [8, 4, 4, 4, 12].map((length) => String(n).repeat(length)).join('-'),
    stage,
    created_at: 1760000000 + n,
    error: null,
    archive: `archive-${n}.tar`,
    automatic: false,
  });
  const failed = backup(2, 'failed');
  let items = [backup(1, 'complete'), failed, backup(3, 'archiving')];
  const deleted: string[] = [];
  await page.route('**/api/v1/admin/backups**', (route) => {
    const request = route.request();
    if (request.method() === 'DELETE') {
      const id = new URL(request.url()).pathname.split('/').pop()!;
      deleted.push(id);
      items = items.filter((item) => item.id !== id);
      return route.fulfill({ json: { deleted: true } });
    }
    return route.fulfill({
      json: {
        items,
        destination: '/backups',
        policy: { policy: 'manual', retain: 7, format: 'plaintext' },
        passphrase_saved: false,
        automatic: null,
        window: { start: 3, end: 5 },
        timezone: 'UTC',
      },
    });
  });
  await page.goto('/');
  const row = (archive: string) =>
    page
      .getByRole('region', { name: 'Backup archives' })
      .getByRole('row')
      .filter({ hasText: archive });
  const remove = (archive: string) =>
    row(archive).getByRole('button', { name: 'Delete this backup' });
  await expect(remove('archive-1.tar')).toBeVisible();
  await expect(remove('archive-2.tar')).toBeVisible();
  // An unfinished operation keeps what its recovery needs.
  await expect(remove('archive-3.tar')).toHaveCount(0);
  page.once('dialog', (dialog) => dialog.dismiss());
  await remove('archive-1.tar').click();
  await expect(row('archive-1.tar')).toBeVisible();
  expect(deleted).toEqual([]);
  page.once('dialog', (dialog) => dialog.accept());
  await remove('archive-2.tar').click();
  await expect(row('archive-2.tar')).toHaveCount(0);
  expect(deleted).toEqual([failed.id]);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('a started backup keeps its guidance while the server restarts', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'backups',
  });
  let reachable = true;
  await page.route('**/api/v1/admin/backups**', (route) => {
    if (route.request().method() === 'POST')
      return route.fulfill({
        json: {
          id: '22222222-2222-2222-2222-222222222222',
          stage: 'queued',
          created_at: 1760000000,
          error: null,
          archive: '',
        },
      });
    if (!reachable)
      return route.fulfill({
        status: 502,
        contentType: 'text/html',
        body: '<h1>Bad gateway</h1>',
      });
    return route.fulfill({
      json: {
        items: [],
        destination: '/backups',
        policy: { policy: 'manual', retain: 7, format: 'encrypted' },
        passphrase_saved: false,
        automatic: null,
        window: { start: 3, end: 5 },
      },
    });
  });
  await page.goto('/');
  await page.getByLabel('Backup passphrase').fill('started backup passphrase');
  await page
    .getByRole('switch', {
      name: 'I understand that services will temporarily stop.',
    })
    .check();
  reachable = false;
  await page
    .getByRole('button', { name: 'Create encrypted backup', exact: true })
    .click();
  const guidance = page.getByText(/^Operation started\./);
  const refreshError = page.getByText(
    "Couldn't refresh backups: Request failed (502)",
  );
  await expect(guidance).toBeVisible();
  await expect(refreshError).toBeVisible();
  reachable = true;
  await page
    .getByRole('button', { name: 'Refresh backups', exact: true })
    .click();
  await expect(refreshError).toHaveCount(0);
  await expect(guidance).toBeVisible();
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('plaintext backups ask for a passphrase only to restore an encrypted archive', async ({
  page,
}) => {
  const fixture = await installUiFixture(page, {
    role: 'admin',
    settingsSection: 'backups',
  });
  const archive = (id: string, format: 'encrypted' | 'plaintext') => ({
    id,
    stage: 'complete',
    created_at: 1760000000,
    error: null,
    archive: `${id}.${format === 'plaintext' ? 'tar' : 'age'}`,
    format,
    automatic: true,
  });
  const plaintext = archive(
    '44444444-4444-4444-4444-444444444444',
    'plaintext',
  );
  const encrypted = archive(
    '55555555-5555-5555-5555-555555555555',
    'encrypted',
  );
  const policy = { policy: 'automatic', retain: 7, format: 'encrypted' };
  const posted: Record<string, unknown>[] = [];
  await page.route('**/api/v1/admin/backups**', (route) => {
    const request = route.request();
    if (request.method() !== 'POST')
      return route.fulfill({
        json: {
          items: [plaintext, encrypted],
          destination: '/backups',
          policy,
          passphrase_saved: false,
          automatic: null,
          window: { start: 3, end: 5 },
          timezone: 'UTC',
        },
      });
    posted.push({
      path: new URL(request.url()).pathname,
      ...request.postDataJSON(),
    });
    return route.fulfill({ json: { ...plaintext, stage: 'queued' } });
  });
  await page.goto('/');
  const passphrase = page.getByLabel('Backup passphrase', { exact: true });
  await expect(passphrase).toBeVisible();
  await page
    .getByRole('group', { name: 'Backup format' })
    .getByRole('button', { name: 'Plaintext' })
    .click();
  await expect
    .poll(() => posted.at(-1))
    .toEqual({
      path: '/api/v1/admin/backups/policy',
      policy: 'automatic',
      retain: 7,
      format: 'plaintext',
    });
  await expect(passphrase).toHaveCount(0);
  await expect(
    page
      .getByRole('region', { name: 'Automatic backups' })
      .getByText('Passphrase', {
        exact: true,
      }),
  ).toHaveCount(0);
  await page
    .getByRole('switch', {
      name: 'I understand that services will temporarily stop.',
    })
    .check();
  await page
    .getByRole('button', { name: 'Create plaintext backup', exact: true })
    .click();
  await expect
    .poll(() => posted.at(-1))
    .toEqual({
      path: '/api/v1/admin/backups',
      confirm: true,
    });
  const restore = page
    .getByRole('region', { name: 'Backup archives' })
    .getByRole('button', { name: 'Restore this backup' });
  const restoreSelected = page.getByRole('button', {
    name: 'Restore selected state',
  });
  await restore.nth(1).click();
  await page.getByLabel('Type RESTORE to confirm').fill('RESTORE');
  await expect(restoreSelected).toBeDisabled();
  await passphrase.fill('an older archive passphrase');
  await restoreSelected.click();
  await expect
    .poll(() => posted.at(-1))
    .toEqual({
      path: `/api/v1/admin/backups/${encrypted.id}/restore`,
      passphrase: 'an older archive passphrase',
      confirm: true,
    });
  await restore.nth(0).click();
  await expect(passphrase).toHaveCount(0);
  await page.getByLabel('Type RESTORE to confirm').fill('RESTORE');
  await restoreSelected.click();
  await expect
    .poll(() => posted.at(-1))
    .toEqual({
      path: `/api/v1/admin/backups/${plaintext.id}/restore`,
      confirm: true,
    });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});
