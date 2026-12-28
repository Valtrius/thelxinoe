import { expect, test, type Page } from '@playwright/test';
import { closePlayer } from './helpers/player';

// The app opens from its service worker when the server can't be reached.
test.use({ serviceWorkers: 'allow' });

test.beforeEach(async ({ request }) => {
  await request.post('/__mock/reset');
});

async function playing(page: Page) {
  const video = page.locator('video');
  await expect
    .poll(() =>
      video.evaluate((element: HTMLVideoElement) => element.readyState),
    )
    .toBeGreaterThanOrEqual(2);
  await expect
    .poll(() =>
      video.evaluate((element: HTMLVideoElement) => element.currentTime),
    )
    .toBeGreaterThan(0.5);
}

test('a movie saved to the device plays from it, with or without the server', async ({
  page,
  context,
}) => {
  const title = 'Beyond the Horizon';
  await page.goto('/#library/movies/movie-0');
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  await page
    .getByRole('button', { name: `More actions for ${title}`, exact: true })
    .click();
  await page.getByRole('menuitem', { name: 'Save to device' }).click();
  await page.getByRole('link', { name: 'On this device' }).click();
  const play = page
    .getByRole('listitem')
    .getByRole('button', { name: `Play ${title}` });
  await expect(play).toBeVisible();
  await expect(
    page.getByRole('menuitem', { name: 'Save to device' }),
  ).toHaveCount(0);

  // Online, the copy plays without fetching its media again.
  const media: string[] = [];
  page.on('request', (request) => {
    const url = request.url();
    if (url.includes('/mock-media/') || url.includes('/device-copies/file'))
      media.push(url);
  });
  await play.click();
  await playing(page);
  expect(media).toEqual([]);
  await closePlayer(page);

  // Without the server, the app opens on the copies, which still play.
  await context.setOffline(true);
  await page.reload();
  await expect(page.getByText('Server unreachable')).toBeVisible();
  await page.getByRole('button', { name: `Play ${title}` }).click();
  await playing(page);
  await closePlayer(page);

  // Back online, the app returns and the server hears of that playback.
  const reported = page.waitForRequest(
    (request) =>
      request.url().endsWith('/api/v1/device-copies/played') &&
      request.method() === 'POST',
    { timeout: 30000 },
  );
  await context.setOffline(false);
  const [item] = (await reported).postDataJSON().items;
  expect(item).toMatchObject({ media_id: 'movie-0', generation: 'preview' });
  expect(item.position).toBeGreaterThan(0);
  await expect(
    page.getByRole('navigation', { name: 'Main navigation' }),
  ).toBeVisible();
});

test('deleting a copy frees it from the device', async ({ page }) => {
  const title = 'Beyond the Horizon';
  await page.goto('/#library/movies/movie-0');
  await page
    .getByRole('button', { name: `More actions for ${title}`, exact: true })
    .click();
  await page.getByRole('menuitem', { name: 'Save to device' }).click();
  await page.getByRole('link', { name: 'On this device' }).click();
  await expect(
    page.getByRole('listitem').getByRole('button', { name: `Play ${title}` }),
  ).toBeVisible();
  await page
    .getByRole('button', { name: `Delete ${title} from this device` })
    .click();
  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(page.getByText('Nothing saved on this device')).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const root = await navigator.storage.getDirectory();
        const names: string[] = [];
        const copies = await root.getDirectoryHandle('device-copies');
        for await (const [name] of copies.entries()) names.push(name);
        return names.filter((name) => name !== 'owner.json');
      }),
    )
    .toEqual([]);
});

test('a title menu taller than the space above its button scrolls inside the screen', async ({
  page,
}) => {
  await page.setViewportSize({ width: 354, height: 520 });
  const title = 'Beyond the Horizon';
  await page.goto('/#library/movies/movie-0');
  const trigger = page.getByRole('button', {
    name: `More actions for ${title}`,
    exact: true,
  });
  await trigger.click();
  const menu = page.getByRole('menu', { name: `Actions for ${title}` });
  await expect(menu.getByRole('menuitem').first()).toBeVisible();
  const box = (await menu.boundingBox())!;
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(box.y + box.height).toBeLessThanOrEqual(520);
});

async function save(page: Page, id: string, title: string) {
  await page.goto(`/#library/movies/${id}`);
  await page
    .getByRole('button', { name: `More actions for ${title}`, exact: true })
    .click();
  await page.getByRole('menuitem', { name: 'Save to device' }).click();
}

test('the download dock follows saving across pages, and pauses, queues and finishes', async ({
  page,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { rate: 1_000_000 } });
  await save(page, 'movie-0', 'Beyond the Horizon');
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText('Beyond the Horizon');
  await expect(dock).toContainText(/\d+% · .+ of .+ · .+\/s/);

  await dock.getByRole('button', { name: 'Pause Beyond the Horizon' }).click();
  await expect(dock).toContainText(/Paused · \d+%/);
  // What the stopped chunk wrote is counted once it stops.
  await page.waitForTimeout(500);
  const paused = await dock.textContent();
  await page.waitForTimeout(1500);
  expect(await dock.textContent()).toBe(paused);
  await dock.getByRole('button', { name: 'Resume Beyond the Horizon' }).click();
  await expect(dock).toContainText(/\d+% · /);
  await expect(dock).not.toContainText('Paused');

  // A copy saved meanwhile waits for the first, on any page.
  await save(page, 'movie-1', 'Nightfall');
  await page.goto('/#library/shows');
  await expect(dock).toContainText('Beyond the Horizon');
  await dock.getByRole('button', { name: '1 more queued' }).click();
  const queued = dock.getByRole('list', { name: 'Queued' });
  await expect(queued).toContainText('Nightfall');
  await expect(queued).toContainText('Queued');
  await queued.getByRole('button', { name: 'Cancel Nightfall' }).click();
  await expect(dock.getByRole('button', { name: /more queued/ })).toHaveCount(
    0,
  );

  await expect(dock).toContainText('Saved to this device', { timeout: 30000 });
  await expect(
    dock.getByRole('button', { name: 'Play Beyond the Horizon' }),
  ).toBeVisible();
  await expect(dock).toHaveCount(0, { timeout: 10000 });
});

test('cancelling a copy in the dock deletes what arrived', async ({
  page,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { rate: 500_000 } });
  await save(page, 'movie-0', 'Beyond the Horizon');
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText(/[1-9]\d*% · /);
  await dock.getByRole('button', { name: 'Cancel Beyond the Horizon' }).click();
  await dock
    .getByRole('button', { name: 'Cancel saving Beyond the Horizon' })
    .click();
  await expect(dock).toHaveCount(0);
  await page.goto('/#device');
  await expect(page.getByText('Nothing saved on this device')).toBeVisible();
});

test('only the tab that transfers shows the dock', async ({
  page,
  context,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { rate: 500_000 } });
  await save(page, 'movie-0', 'Beyond the Horizon');
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText(/\d+% · /);
  const other = await context.newPage();
  await other.goto('/#library/movies');
  await expect(
    other.getByRole('navigation', { name: 'Main navigation' }),
  ).toBeVisible();
  await expect(
    other.getByRole('region', { name: 'Saving to device' }),
  ).toHaveCount(0);

  // What the other tab saves and deletes, the transferring tab does.
  await save(other, 'movie-1', 'Nightfall');
  await expect(
    dock.getByRole('button', { name: '1 more queued' }),
  ).toBeVisible();
  await other.goto('/#device');
  await other
    .getByRole('button', { name: 'Delete Beyond the Horizon from this device' })
    .click();
  await other.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(dock).toContainText('Nightfall');
  await expect(dock).not.toContainText('Beyond the Horizon');
  await expect(
    other.getByRole('listitem').filter({ hasText: 'Beyond the Horizon' }),
  ).toHaveCount(0);

  // The other tab takes over once the first closes.
  await page.close();
  await expect(
    other.getByRole('region', { name: 'Saving to device' }),
  ).toContainText('Nightfall');
});

test('a copy the server converts waits for it, then downloads what it prepared', async ({
  page,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { prepare: 2 } });
  const files: string[] = [];
  page.on('request', (sent) => {
    if (sent.url().includes('/device-copies/file?')) files.push(sent.url());
  });
  await save(page, 'movie-0', 'Beyond the Horizon');
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText('Preparing on the server');
  await expect(dock).toContainText('Preparing on the server · 66%', {
    timeout: 10000,
  });
  await expect(dock).toContainText('Saved to this device', { timeout: 30000 });
  expect(files.length).toBeGreaterThan(0);
  expect(files.every((url) => url.includes('prepared=prepared-preview'))).toBe(
    true,
  );
});

test('a season saves its episodes in order, and offers what is missing again', async ({
  page,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { rate: 500_000 } });
  await page.goto('/#library/shows/show-0');
  const menu = page.getByRole('button', {
    name: 'More actions for Season 1',
    exact: true,
  });
  await menu.click();
  await page.getByRole('menuitem', { name: 'Save season to device' }).click();
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText('First Contact');
  await dock.getByRole('button', { name: '3 more queued' }).click();
  const queued = dock.getByRole('list', { name: 'Queued' });
  await expect(queued.getByRole('listitem')).toHaveText([
    /The Crossing/,
    /The Signal/,
    /Homeward/,
  ]);

  await queued.getByRole('button', { name: 'Cancel The Signal' }).click();
  await expect(queued).not.toContainText('The Signal');
  await menu.click();
  await expect(
    page.getByRole('menuitem', { name: 'Save season to device' }),
  ).toHaveCount(0);
  await page
    .getByRole('menuitem', { name: 'Save 1 more episode to device' })
    .click();
  await expect(queued.getByRole('listitem').last()).toContainText('The Signal');
});

test('a watchlist saves its videos in order, after the ones already saved', async ({
  page,
  request,
}) => {
  await request.post('/__mock/device-copies', { data: { rate: 500_000 } });
  await page.goto('/#online/youtube');
  await page
    .getByRole('button', { name: 'Open watchlists', exact: true })
    .click();
  const sidebar = page.locator('[data-youtube-watchlist-frame]');
  const row = sidebar
    .locator('[data-list-item-key]')
    .filter({ hasText: 'After the Rain' });
  await row.hover();
  await row
    .getByRole('button', { name: 'Save to device', exact: true })
    .click();
  const dock = page.getByRole('region', { name: 'Saving to device' });
  await expect(dock).toContainText('After the Rain');

  const settings = sidebar.getByRole('button', {
    name: 'Watchlist settings',
    exact: true,
  });
  await settings.click();
  const save = page
    .getByRole('dialog', { name: 'Watchlist settings', exact: true })
    .getByRole('button', { name: 'Save 5 more videos to device', exact: true });
  await save.click();
  await dock.getByRole('button', { name: '5 more queued' }).click();
  await expect(
    dock.getByRole('list', { name: 'Queued' }).getByRole('listitem'),
  ).toHaveText([
    /A Quiet Journey/,
    /Open Water/,
    /Parallel Worlds/,
    /The Observatory/,
    /Golden Hour/,
  ]);
  await settings.click();
  await expect(
    page.getByRole('dialog', { name: 'Watchlist settings', exact: true }),
  ).toBeVisible();
  await expect(save).toHaveCount(0);
});

test('individual and bulk watchlist saves use the files the server can supply', async ({
  page,
}) => {
  await page.route('**/api/v1/online/youtube/watchlists?*', async (route) => {
    const lists = await (await route.fetch()).json();
    const [missing, ready, live, upcoming] = lists[0].items;
    for (const item of [missing, ready])
      item.video.availabilityStatus = 'unavailable';
    ready.video.download = { ...ready.video.download, status: 'ready' };
    live.video.broadcastState = 'live';
    live.video.isLive = true;
    upcoming.video.broadcastState = 'upcoming';
    upcoming.video.isUpcoming = true;
    lists[0].items = [missing, ready, live, upcoming];
    await route.fulfill({ json: lists });
  });
  await page.goto('/#online/youtube/watchlists/1');
  const sidebar = page.locator('[data-youtube-watchlist-frame]');
  const rows = sidebar.locator('[data-list-item-key]');
  const save = (index: number) =>
    rows
      .nth(index)
      .getByRole('button', { name: 'Save to device', exact: true });
  await rows.first().hover();
  await expect(save(0)).toBeDisabled();
  for (const index of [2, 3]) {
    await rows.nth(index).hover();
    await expect(save(index)).toHaveCount(0);
  }
  await page.route('**/api/v1/online/youtube', async (route) => {
    const account = await (await route.fetch()).json();
    await route.fulfill({ json: { ...account, downloads_enabled: false } });
  });
  await page.reload();
  await rows.nth(1).hover();
  await expect(save(1)).toBeEnabled();
  await sidebar.getByRole('button', { name: 'Watchlist settings' }).click();
  const starts: string[] = [];
  await page.route('**/api/v1/device-copies', async (route) => {
    starts.push(route.request().postDataJSON().media_id);
    await route.continue();
  });
  await page.getByRole('button', { name: 'Save watchlist to device' }).click();
  await expect.poll(() => starts).toEqual(['youtube:preview0005']);
  await expect(page.getByRole('button', { name: /more queued/ })).toHaveCount(
    0,
  );
});

test('stopping a queued watchlist copy while the batch is being written saves the remaining videos', async ({
  page,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto('/#online/youtube/watchlists/1');
  const sidebar = page.locator('[data-youtube-watchlist-frame]');
  await sidebar.getByRole('button', { name: 'Watchlist settings' }).click();
  await page.evaluate(() => {
    const original = FileSystemDirectoryHandle.prototype.getFileHandle;
    const released = new Promise<void>((resolve) =>
      window.addEventListener('release-copy-write', () => resolve(), {
        once: true,
      }),
    );
    FileSystemDirectoryHandle.prototype.getFileHandle = async function (
      name,
      options,
    ) {
      if (
        this.name === 'youtube%3Apreview0004' &&
        name === 'copy.json' &&
        options?.create
      ) {
        FileSystemDirectoryHandle.prototype.getFileHandle = original;
        await released;
      }
      return original.call(this, name, options);
    };
  });
  await page.getByRole('button', { name: 'Save watchlist to device' }).click();
  const row = sidebar.locator('[data-list-item-key="preview0005"]');
  await row.hover();
  await row.getByRole('button', { name: 'Stop saving to device' }).click();
  await page.evaluate(() =>
    window.dispatchEvent(new Event('release-copy-write')),
  );
  const stored = () =>
    page.evaluate(async () => {
      const root = await (
        await navigator.storage.getDirectory()
      ).getDirectoryHandle('device-copies');
      const ids = [];
      for await (const handle of root.values()) {
        if (
          handle.kind === 'directory' &&
          (await (handle as FileSystemDirectoryHandle)
            .getFileHandle('copy.json')
            .catch(() => undefined))
        )
          ids.push(decodeURIComponent(handle.name));
      }
      return ids.sort();
    });
  await expect
    .poll(stored)
    .toEqual([4, 6, 7, 8, 9].map((id) => 'youtube:preview000' + id));
  expect(errors).toEqual([]);
});
