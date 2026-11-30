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
  const play = page.getByRole('button', { name: `Play ${title}` });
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
    page.getByRole('button', { name: `Play ${title}` }),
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
