import { expect, test, type Locator, type Page } from '@playwright/test';
import { hold } from './helpers/touch';
import { openedSeasons } from '../scripts/mock/seasons.mjs';

test.beforeEach(async ({ request }) => {
  await request.post('/__mock/reset');
});

test.afterEach(async ({ request }) => {
  expect(
    (await (await request.get('/__mock/diagnostics')).json()).unhandled,
  ).toEqual([]);
});

function track(page: Page) {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('response', (response) => {
    if (response.status() >= 400)
      errors.push(`${response.status()} ${response.url()}`);
  });
  return errors;
}

// Leave the app before switching roles: a request it still sends would be
// answered for the new role, such as a 403 for an administrator page.
async function view(page: Page, role: 'admin' | 'user') {
  await page.goto('about:blank');
  await page.request.post('/__mock/viewer', { data: { role } });
}

const card = (page: Page, id: string) =>
  page.locator(`article[data-layout-key="library:${id}"]`);

async function cardMenu(page: Page, id: string, title: string) {
  await card(page, id).hover();
  await card(page, id)
    .getByRole('button', { name: `More actions for ${title}`, exact: true })
    .click();
  return page.getByRole('menu');
}

test('posters and title pages show Radarr and Sonarr status in each role', async ({
  page,
}, info) => {
  const errors = track(page);
  await page.goto('/#library/movies');
  await expect(card(page, 'tmdb:35').locator('[data-title-chip]')).toHaveText(
    '42%',
  );
  await expect(card(page, 'tmdb:38').locator('[data-title-chip]')).toHaveText(
    'Queued',
  );
  await expect(card(page, 'movie-22').locator('[data-title-chip]')).toHaveText(
    'Missing',
  );
  await expect(card(page, 'movie-23').locator('[data-title-chip]')).toHaveText(
    'Not monitored',
  );
  await expect(card(page, 'movie-0').locator('[data-title-chip]')).toHaveCount(
    0,
  );
  // Only what will not come is greyed out, whether Radarr has it alone or not.
  const art = (id: string) => card(page, id).locator('img[data-art]');
  await expect(art('movie-23')).toHaveClass(/grayscale/);
  await expect(art('tmdb:37')).not.toHaveClass(/grayscale/);
  await page.goto('/#library/shows');
  await expect(
    page.locator('[data-title-chip="available"]').first(),
  ).toHaveText(/^\d+\/\d+$/);
  await page.goto('/#library/movies');
  await card(page, 'tmdb:35').locator('.card-primary').click();
  await expect(
    page.getByRole('heading', { level: 1, name: 'The Quiet Harbor' }),
  ).toBeVisible();
  await expect(page.locator('[data-title-status="downloading"]')).toContainText(
    'Downloading 42%',
  );
  await page.getByRole('button', { name: 'Back to movies' }).click();

  await page.goto('/#library/shows/show-0');
  await expect(page.locator('[data-title-status]').first()).toHaveText(
    /8 of 9 episodes/,
  );
  await page.getByRole('tab', { name: 'Season 2' }).click();
  const missing = page.getByRole('listitem').filter({ hasText: 'Homeward' });
  await expect(missing.last()).toBeVisible();
  await expect(
    page.locator('ol [data-title-status="missing"]').first(),
  ).toHaveText('Missing');
  await expect(page.locator('ol [data-title-status="upcoming"]')).toHaveText(
    /^Coming /,
  );
  await page.screenshot({ path: info.outputPath('admin-series.png') });

  await view(page, 'user');
  await page.goto('/#library/movies');
  await expect(card(page, 'movie-22').locator('[data-title-chip]')).toHaveText(
    'Not available',
  );
  await expect(card(page, 'movie-23').locator('[data-title-chip]')).toHaveText(
    'Not available',
  );
  await page.goto('/#library/shows/show-0/season-1/episode-7');
  await expect(page.getByRole('tab', { name: 'Season 2' })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await expect(page.locator('ol [data-title-status="missing"]')).toHaveCount(0);
  await expect(page.locator('ol [data-title-status="unavailable"]')).toHaveText(
    'Not available',
  );
  await page.screenshot({ path: info.outputPath('user-series.png') });
  expect(errors).toEqual([]);
});

test('title menus keep administration actions behind the three dots', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#library/movies');
  let menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await expect(menu.getByText('Administration')).toBeVisible();
  await menu.getByRole('menuitemcheckbox', { name: 'Keep' }).click();
  await expect(
    page.getByText('Kept: automatic cleanup skips it.'),
  ).toBeVisible();
  menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await expect(
    menu.getByRole('menuitemcheckbox', { name: 'Keep' }),
  ).toHaveAttribute('aria-checked', 'true');
  await expect(
    menu.getByRole('menuitemcheckbox', { name: /^Monitored/ }),
  ).toHaveAttribute('aria-checked', 'true');
  // Kept files can't be deleted until Keep is turned off.
  await menu.getByRole('menuitem', { name: 'Delete files…' }).click();
  let dialog = page.getByRole('dialog', { name: /Delete files/ });
  await expect(dialog).toContainText('Keep is on. Turn it off first.');
  await expect(
    dialog.getByRole('button', { name: 'Delete files', exact: true }),
  ).toBeDisabled();
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await menu.getByRole('menuitemcheckbox', { name: 'Keep' }).click();
  await expect(
    page.getByText('Automatic cleanup may remove it again.'),
  ).toBeVisible();
  menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await menu.getByRole('menuitem', { name: 'Delete files…' }).click();
  dialog = page.getByRole('dialog', { name: /Delete files/ });
  await expect(dialog.getByText('from disk', { exact: false })).toBeVisible();
  await dialog
    .getByRole('button', { name: 'Delete files', exact: true })
    .click();
  await expect(dialog).toHaveCount(0);
  // Deleting also unmonitors the title, so Radarr will not fetch it again.
  await expect(card(page, 'movie-1').locator('[data-title-chip]')).toHaveText(
    'Not monitored',
  );
  menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await expect(
    menu.getByRole('menuitemcheckbox', { name: /^Monitored/ }),
  ).toHaveAttribute('aria-checked', 'false');
  await page.keyboard.press('Escape');

  await view(page, 'user');
  await page.goto('/#library/movies');
  menu = await cardMenu(page, 'movie-0', 'Beyond the Horizon');
  await expect(
    menu.getByRole('menuitem', { name: 'Mark watched' }),
  ).toBeVisible();
  await expect(menu.getByText('Administration')).toHaveCount(0);
  await expect(menu.getByRole('menuitem', { name: 'Fix match…' })).toHaveCount(
    0,
  );
  await page.keyboard.press('Escape');
  await page.goto('/#library/movies/movie-0');
  await expect(
    page.getByRole('heading', { level: 1, name: 'Beyond the Horizon' }),
  ).toBeVisible();
  await page
    .getByRole('button', {
      name: 'More actions for Beyond the Horizon',
      exact: true,
    })
    .click();
  await expect(page.getByRole('menu').getByText('Administration')).toHaveCount(
    0,
  );
  expect(errors).toEqual([]);
});

test('unmatched movies offer a match without a failing refresh action', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#library/movies');
  let menu = await cardMenu(page, 'movie-0', 'Beyond the Horizon');
  await expect(
    menu.getByRole('menuitem', { name: 'Refresh metadata' }),
  ).toHaveCount(0);
  await menu.getByRole('menuitem', { name: 'Fix match…' }).click();
  const dialog = page.getByRole('dialog', {
    name: 'Fix match · Beyond the Horizon',
  });
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByRole('button', { name: 'Refresh metadata' }),
  ).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Search media service' }).click();
  await expect(
    dialog.getByRole('button', { name: 'Use this match' }).first(),
  ).toBeVisible();
  const matched = page.waitForRequest(
    (request) =>
      request.method() === 'POST' &&
      request.url().endsWith('/catalog/movie-0/match'),
  );
  await dialog.getByRole('button', { name: 'Use this match' }).first().click();
  expect((await matched).postDataJSON()).toEqual({
    service_id: 'manager-radarr',
    service_generation: 'preview',
    external_id: 'movie-0',
  });
  await expect(dialog.getByRole('status')).toHaveText('Match queued.');
  await page.keyboard.press('Escape');
  menu = await cardMenu(page, 'movie-1', 'Nightfall');
  const refreshed = page.waitForRequest(
    (request) =>
      request.method() === 'POST' &&
      request.url().endsWith('/catalog/movie-1/refresh'),
  );
  await menu.getByRole('menuitem', { name: 'Refresh metadata' }).click();
  await refreshed;
  expect(errors).toEqual([]);
});

test('movies can leave Radarr and its lists, with the choices remembered', async ({
  page,
}, info) => {
  const errors = track(page);
  await page.goto('/#library/movies');
  let menu = await cardMenu(page, 'movie-1', 'Nightfall');
  await menu.getByRole('menuitem', { name: 'Delete files…' }).click();
  let dialog = page.getByRole('dialog', { name: /Delete files/ });
  const remove = () =>
    dialog.getByRole('checkbox', { name: 'Remove from Radarr', exact: true });
  const exclude = () =>
    dialog.getByRole('checkbox', {
      name: "Add to Radarr's exclusion list",
      exact: true,
    });
  await expect(remove()).not.toBeChecked();
  await expect(exclude()).not.toBeChecked();
  await remove().check();
  await exclude().check();
  await dialog.screenshot({ path: info.outputPath('delete-movie.png') });
  const executed = page.waitForRequest(/\/operations\/[^/]+\/execute$/);
  await dialog
    .getByRole('button', { name: 'Delete files', exact: true })
    .click();
  expect((await executed).postDataJSON()).toEqual({
    remove: true,
    exclude: true,
  });
  await expect(dialog).toHaveCount(0);
  // Without files or Radarr, the movie leaves the library.
  await expect(card(page, 'movie-1')).toHaveCount(0);

  await expect
    .poll(async () => {
      const saved = await (
        await page.request.get('/api/v1/me/appearance')
      ).json();
      return saved.provider_preferences['movie-deletion'];
    })
    .toBe(JSON.stringify({ remove: true, exclude: true }));
  await page.reload();
  menu = await cardMenu(page, 'movie-7', 'Parallel Worlds');
  await menu.getByRole('menuitem', { name: 'Delete files…' }).click();
  dialog = page.getByRole('dialog', { name: /Delete files/ });
  await expect(remove()).toBeChecked();
  await expect(exclude()).toBeChecked();
  await remove().uncheck();
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();

  // An unmonitored movie without files can only be removed from Radarr.
  menu = await cardMenu(page, 'movie-23', 'First Light II');
  await expect(
    menu.getByRole('menuitem', { name: 'Delete files…' }),
  ).toHaveCount(0);
  await menu.getByRole('menuitem', { name: 'Remove from Radarr…' }).click();
  dialog = page.getByRole('dialog', { name: /Remove from Radarr/ });
  await expect(exclude()).toBeChecked();
  await dialog.screenshot({ path: info.outputPath('remove-movie.png') });
  let removed = page.waitForRequest(/\/admin\/movies\//);
  await dialog
    .getByRole('button', { name: 'Remove from Radarr', exact: true })
    .click();
  let request = await removed;
  expect(request.method()).toBe('DELETE');
  expect(new URL(request.url()).pathname).toBe('/api/v1/admin/movies/movie-23');
  expect(new URL(request.url()).searchParams.get('exclude')).toBe('true');
  await expect(dialog).toHaveCount(0);
  await expect(card(page, 'movie-23')).toHaveCount(0);

  // So can a movie only Radarr lists, which then leaves the library.
  menu = await cardMenu(page, 'tmdb:37', 'Signal Fire');
  await menu.getByRole('menuitem', { name: 'Remove from Radarr…' }).click();
  dialog = page.getByRole('dialog', { name: /Remove from Radarr/ });
  await exclude().uncheck();
  removed = page.waitForRequest(/\/admin\/movies\//);
  await dialog
    .getByRole('button', { name: 'Remove from Radarr', exact: true })
    .click();
  request = await removed;
  expect(decodeURIComponent(new URL(request.url()).pathname)).toBe(
    '/api/v1/admin/movies/tmdb:37',
  );
  expect(new URL(request.url()).searchParams.get('exclude')).toBe('false');
  await expect(card(page, 'tmdb:37')).toHaveCount(0);

  await view(page, 'user');
  await page.goto('/#library/movies');
  await expect(card(page, 'tmdb:38')).toBeVisible();
  await expect(
    card(page, 'tmdb:38').getByRole('button', { name: /^More actions/ }),
  ).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('a whole show or season joins Watch Later and leaves it once watched', async ({
  page,
}) => {
  const errors = track(page);
  await view(page, 'user');
  await page.goto('/#library/shows/show-1');
  const later = page.getByRole('button', { name: 'Watch Later', exact: true });
  await later.click();
  await expect(later).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: 'More actions for Season 1' }).click();
  await page.getByRole('menuitem', { name: 'Add to Watch Later' }).click();
  await expect(page.getByText('Added to Watch Later.')).toBeVisible();
  await page.goto('/#home');
  await expect(
    page.locator('article[data-layout-key="home-Watch later:show-1"]'),
  ).toBeVisible();
  await expect(
    page.locator('article[data-layout-key="home-Watch later:season-2"]'),
  ).toBeVisible();
  for (let i = 8; i < 16; i++)
    expect(
      (
        await page.request.put(`/api/v1/catalog/episode-${i}/state`, {
          data: { watched: true },
        })
      ).ok(),
    ).toBe(true);
  for (const id of ['show-1', 'season-2'])
    expect(
      (await (await page.request.get(`/api/v1/catalog/${id}/state`)).json())
        .watch_later,
    ).toBe(false);
  await page.goto('/#library/shows/show-1');
  await expect(
    page.getByRole('button', { name: 'Watch Later', exact: true }),
  ).toHaveAttribute('aria-pressed', 'false');
  expect(errors).toEqual([]);
});

test('requests open their title and keep secondary actions in a menu', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#requests');
  await expect(
    page.getByRole('heading', { name: 'Media requests', exact: true }),
  ).toBeVisible();
  // A Seerr request; music requests below it may load first.
  const pending = page
    .locator('article')
    .filter({ hasText: 'Pending approval' })
    .filter({ has: page.getByRole('button', { name: /^More actions for / }) })
    .first();
  await expect(pending.getByRole('button', { name: 'Approve' })).toBeVisible();
  await pending.getByRole('button', { name: /^More actions for / }).click();
  await expect(
    page.getByRole('menuitem', { name: 'Cancel request' }),
  ).toBeVisible();
  await page.keyboard.press('Escape');
  await pending.locator('button').first().click();
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Back to discover', exact: true }),
  ).toBeVisible();

  await view(page, 'user');
  await page.goto('/#requests');
  const own = page.locator('article').filter({ hasText: 'Pending approval' });
  await expect(own.first()).toBeVisible();
  await expect(own.getByRole('button', { name: 'Approve' })).toHaveCount(0);
  await own
    .getByRole('button', { name: /^More actions for / })
    .first()
    .click();
  await expect(
    page.getByRole('menuitem', { name: 'Cancel request' }),
  ).toBeVisible();
  // Music requests follow, without approval for a regular user.
  const music = page.getByRole('region', { name: 'Music requests' });
  await expect(music).toContainText('Harbor Lights');
  await expect(music.getByRole('button', { name: 'Approve' })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('libraries scan without manual folder settings', async ({ page }) => {
  const errors = track(page);
  for (const [library, title] of [
    ['movies', 'Movies'],
    ['shows', 'Shows'],
    ['music', 'Music'],
  ]) {
    await page.goto(`/#library/${library}`);
    await page.getByRole('button', { name: `Scan ${library} library` }).click();
    await expect(
      page
        .getByRole('status')
        .filter({ has: page.getByRole('heading', { name: title }) }),
    ).toContainText('Scanning 1 library folder.');
  }
  await page.goto('/#settings/server');
  await expect(
    page.getByRole('heading', { name: 'Display defaults', exact: true }),
  ).toBeVisible();
  await expect(page.locator('#server-library')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Add folder' })).toHaveCount(0);

  await view(page, 'user');
  await page.goto('/#library/shows');
  await expect(card(page, 'show-0')).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Scan shows library' }),
  ).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('the scan button cannot send a second scan until the first is sent', async ({
  page,
}) => {
  const errors = track(page);
  let release = () => {};
  const released = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/api/v1/catalog/roots/*/scan', async (route) => {
    await released;
    await route.continue();
  });
  await page.goto('/#library/shows');
  const scan = page.getByRole('button', { name: 'Scan shows library' });
  await scan.click();
  await expect(scan).toBeDisabled();
  release();
  await expect(page.getByText('Scanning 1 library folder.')).toBeVisible();
  await expect(scan).toBeEnabled();
  expect(errors).toEqual([]);
});

test('the library grid pages in every title and keeps them through Back and changes', async ({
  page,
}) => {
  const errors = track(page);
  // A few pages of movies.
  await page.request.post('/__mock/library', { data: { movies: 300 } });
  const all = (
    await (await page.request.get('/api/v1/catalog?kind=movie&limit=0')).json()
  ).total as number;
  await page.goto('/#library/movies');
  const tiles = page.locator('article.library-tile');
  const scroller = page.locator('.workspace-scroll');
  await expect(page.getByText(`${all} items`, { exact: true })).toBeVisible();
  await expect(tiles).toHaveCount(120);
  // Pages load as the grid nears its end, through to the last title.
  await expect
    .poll(async () => {
      await scroller.evaluate((element) => element.scrollTo(0, 1e7));
      return tiles.count();
    })
    .toBe(all);
  await expect(page.getByRole('status', { name: /^Loading more/ })).toHaveCount(
    0,
  );

  const target = card(page, 'movie-300');
  await target.scrollIntoViewIfNeeded();
  const scroll = () => scroller.evaluate((element) => element.scrollTop);
  const before = await scroll();
  expect(before).toBeGreaterThan(0);
  // Back shows every loaded page again without reading them anew.
  const pages: string[] = [];
  page.on('request', (request) => {
    if (/\/api\/v1\/catalog\?.*offset=/.test(request.url()))
      pages.push(request.url());
  });
  await target.locator('.card-primary').click();
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
  await page
    .getByRole('button', { name: 'Back to movies', exact: true })
    .click();
  await expect(target).toBeVisible();
  await expect.poll(scroll).toBe(before);
  await expect(tiles).toHaveCount(all);
  expect(pages).toEqual([]);

  // A change reads the list again with every page it shows, so the reader
  // keeps their place. The title it adds pushes the last one into the next
  // page, which loads near the end.
  await page.request.post('/__mock/library', { data: { movies: 1 } });
  await expect(
    page.getByText(`${all + 1} items`, { exact: true }),
  ).toBeVisible();
  expect(await scroll()).toBe(before);
  await expect(target).toBeInViewport();
  await scroller.evaluate((element) => element.scrollTo(0, 1e7));
  await expect(page.getByRole('status', { name: /^Loading more/ })).toHaveCount(
    0,
  );
  await expect(tiles).toHaveCount(all + 1);
  expect(errors).toEqual([]);
});

for (const touch of [false, true])
  test.describe(touch ? 'tap' : 'click', () => {
    test.use({ hasTouch: touch });

    test('library menus open on a press and pressing away only closes them', async ({
      page,
    }) => {
      const errors = track(page);
      // Cards wide enough for a menu to leave the next card's middle uncovered.
      await page.request.patch('/api/v1/me/appearance', {
        data: { poster_columns: 6 },
      });
      await page.goto('/#library/movies');
      const first = card(page, 'movie-0');
      const below = card(page, 'movie-1').locator('.card-primary');
      const menu = page.getByRole('menu');
      const url = page.url();
      const press = (target: Locator) =>
        touch ? target.tap() : target.click();
      // Forced, as a user presses wherever the card shows, covered or not.
      const pressBelow = () =>
        touch ? below.tap({ force: true }) : below.click({ force: true });

      // Touch devices hide the card's buttons and open its menu on a long press.
      if (touch)
        await hold(page, first.locator('.card-primary'), () =>
          expect(
            menu.getByRole('menuitem', { name: 'Mark watched' }),
          ).toBeVisible(),
        );
      else {
        await first.hover();
        await first.getByRole('button', { name: /^More actions for / }).click();
      }
      await expect(menu).toBeVisible();
      expect(page.url()).toBe(url);
      await pressBelow();
      await expect(menu).toHaveCount(0);
      expect(page.url()).toBe(url);

      await press(
        page.getByRole('button', { name: 'Filter movies', exact: true }),
      );
      const filters = page.getByRole('dialog', { name: 'Filter movies' });
      await expect(filters).toBeVisible();
      await pressBelow();
      await expect(filters).toHaveCount(0);
      expect(page.url()).toBe(url);
      expect(errors).toEqual([]);
    });
  });

test('Home shelves keep every tile landscape without cropping posters', async ({
  page,
}, info) => {
  const errors = track(page);
  for (const [id, flag] of [
    ['movie-2', 'watch_later'],
    ['movie-1', 'watch_later'],
    ['album-3', 'favorite'],
    ['movie-1', 'favorite'],
  ])
    expect(
      (
        await page.request.put(`/api/v1/catalog/${id}/state`, {
          data: { [flag]: true },
        })
      ).ok(),
    ).toBe(true);
  await page.goto('/#home');
  const later = (id: string) =>
    page.locator(`article[data-layout-key="home-Watch later:${id}"]`);
  // Radarr's backdrop fills the tile; a title without one shows its whole poster.
  await later('movie-1').scrollIntoViewIfNeeded();
  await expect(later('movie-1').locator('img[data-art]')).toHaveAttribute(
    'data-art',
    'backdrop',
  );
  await later('movie-2').scrollIntoViewIfNeeded();
  await expect(later('movie-2').locator('img[data-art]')).toBeInViewport();
  await expect(later('movie-2').locator('img[data-art]')).toHaveAttribute(
    'data-art',
    'contained',
  );
  await expect(later('movie-2').locator('img[data-art-backdrop]')).toHaveCount(
    1,
  );
  const favorite = (id: string) =>
    page.locator(`article[data-layout-key="home-Favorites:${id}"] .tile-art`);
  await favorite('album-3').scrollIntoViewIfNeeded();
  const [album, movie] = await Promise.all(
    ['album-3', 'movie-1'].map((id) => favorite(id).boundingBox()),
  );
  expect(album!.height).toBeCloseTo(movie!.height, 0);
  expect(album!.width / album!.height).toBeCloseTo(16 / 9, 1);
  await page.screenshot({ path: info.outputPath('home-shelves.png') });
  expect(errors).toEqual([]);
});

test('a show only Sonarr knows lists its episodes from Discover and the Shows grid', async ({
  page,
}) => {
  const errors = track(page);
  for (const route of ['/#discover/tv/46', '/#library/shows/tmdb%3A46']) {
    await page.goto(route);
    await expect(
      page.getByRole('heading', { level: 1, name: 'Ember Coast' }),
    ).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Season 1' })).toHaveAttribute(
      'aria-selected',
      'true',
    );
    await expect(page.getByRole('tabpanel').getByRole('listitem')).toHaveCount(
      6,
    );
  }
  expect(errors).toEqual([]);
});

test('libraries list every Sonarr show, sort and filter them, and Discover marks them', async ({
  page,
}) => {
  const errors = track(page);
  const tiles = page.locator('article.library-tile');
  await page.goto('/#library/shows');
  // A show watched long ago that Sonarr keeps without files.
  await expect(card(page, 'tmdb:47')).toContainText('Ended');
  await expect(tiles).toHaveCount(26);
  await page.getByRole('button', { name: 'Filter shows', exact: true }).click();
  const filters = page.getByRole('dialog', { name: 'Filter shows' });
  await filters.getByRole('button', { name: /^Not available/ }).click();
  await expect(tiles).toHaveCount(1);
  await filters.getByRole('button', { name: /^Upcoming/ }).click();
  await expect(tiles).toHaveCount(2);
  await filters.getByRole('button', { name: /^Ended/ }).click();
  await expect(tiles).toHaveCount(1);
  await expect(card(page, 'tmdb:47')).toBeVisible();
  // Each user's view is kept for their next visit, once its save lands.
  await expect
    .poll(async () => {
      const saved = await (
        await page.request.get('/api/v1/me/appearance')
      ).json();
      return JSON.parse(
        saved.provider_preferences['library-shows-view'] ?? '{}',
      ).series;
    })
    .toBe('ended');
  await page.reload();
  await expect(tiles).toHaveCount(1);
  await page.getByRole('button', { name: 'Filter shows', exact: true }).click();
  for (const name of [/^Not available/, /^Upcoming/, /^Ended/])
    await expect(filters.getByRole('button', { name })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
  await filters.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(tiles).toHaveCount(26);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Sort shows', exact: true }).click();
  const sorts = page.getByRole('dialog', { name: 'Sort shows' });
  await sorts
    .getByRole('button', { name: 'Year ascending', exact: true })
    .click();
  await expect(tiles.first()).toHaveAttribute(
    'data-layout-key',
    'library:tmdb:47',
  );
  // Cards show the value they are sorted by, as Sonarr's posters do.
  await sorts
    .getByRole('button', { name: 'Size on disk descending', exact: true })
    .click();
  await expect(tiles.first()).toHaveAttribute(
    'data-layout-key',
    'library:show-9',
  );
  await expect(tiles.first()).toContainText('13 GB');
  await expect(card(page, 'tmdb:47')).not.toContainText('GB');

  await page.goto('/#discover');
  const poster = (name: string) =>
    page.getByRole('button', { name: `View ${name}`, exact: true }).first();
  await expect(poster('Harbor Lights').locator('[data-in-library]')).toHaveText(
    'In library',
  );
  await expect(
    poster('Beyond the Horizon').locator('[data-in-library]'),
  ).toHaveCount(0);
  await page.goto('/#discover/tv/47');
  await expect(
    page.getByRole('heading', { level: 1, name: 'Harbor Lights' }),
  ).toBeVisible();
  await expect(
    page.getByRole('article').getByText('Ended', { exact: true }),
  ).toBeVisible();
  expect(errors).toEqual([]);
});

test('status changes reach open grids and title pages without reloading', async ({
  page,
}) => {
  const errors = track(page);
  const advance = (progress: number) =>
    page.request.post('/__mock/titles', { data: { tmdb: 35, progress } });
  await page.goto('/#library/movies');
  const chip = card(page, 'tmdb:35').locator('[data-title-chip]');
  await expect(chip).toHaveText('42%');
  await advance(0.8);
  await expect(chip).toHaveText('80%');
  await chip.click();
  await expect(page.locator('[data-title-status="downloading"]')).toContainText(
    'Downloading 80%',
  );
  await advance(0.9);
  await expect(page.locator('[data-title-status="downloading"]')).toContainText(
    'Downloading 90%',
  );

  // A refresh keeps the season the reader picked over the one the link chose.
  await page.goto('/#library/shows/show-0/season-1/episode-7');
  await expect(page.getByRole('tab', { name: 'Season 2' })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await page.getByRole('tab', { name: 'Season 1' }).click();
  await advance(0.95);
  await expect(page.getByRole('tab', { name: 'Season 1' })).toHaveAttribute(
    'aria-selected',
    'true',
  );
  expect(errors).toEqual([]);
});

test('Keep on a show covers its seasons and episodes and blocks their deletion', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#library/shows/show-2');
  await expect(
    page.getByRole('heading', { level: 1, name: 'The Last Signal' }),
  ).toBeVisible();
  await page
    .getByRole('button', {
      name: 'More actions for The Last Signal',
      exact: true,
    })
    .click();
  await page.getByRole('menuitemcheckbox', { name: 'Keep' }).click();
  await expect(
    page.getByText('Kept: automatic cleanup skips it.'),
  ).toBeVisible();

  await page
    .getByRole('button', { name: 'More actions for Season 1', exact: true })
    .click();
  const keep = page.getByRole('menuitemcheckbox', { name: /^Keep/ });
  await expect(keep).toHaveAttribute('aria-checked', 'true');
  await expect(keep).toHaveAttribute('aria-disabled', 'true');
  await expect(keep).toContainText('with the show');
  await expect(
    page.getByRole('menuitemcheckbox', { name: /^Monitored/ }),
  ).toHaveAttribute('aria-disabled', 'true');
  await page.getByRole('menuitem', { name: 'Delete season files…' }).click();
  const dialog = page.getByRole('dialog', { name: /Delete season files/ });
  await expect(dialog).toContainText('Keep is on for the whole show');
  await expect(
    dialog.getByRole('button', { name: 'Delete season files', exact: true }),
  ).toBeDisabled();
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('phone episode rows put the details, overview and Sonarr actions under the still, across the row', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#library/shows/show-0');
  await page.getByRole('tab', { name: 'Season 2' }).click();
  const rows = page
    .getByRole('list', { name: 'Season 2 episodes' })
    .getByRole('listitem');
  const row = rows.first();
  const still = row.getByRole('button', { name: /^Play episode 1:/ });
  const details = row.locator('p').filter({ hasText: 'WEBDL-1080p' });
  const overview = row.locator('p').filter({ hasText: 'A remote observatory' });
  const missing = rows.filter({
    has: page.locator('[data-title-status="missing"]'),
  });
  const search = missing.getByRole('button', { name: 'Search', exact: true });
  const menu = missing.getByRole('button', { name: /^More actions for / });
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(overview).toBeVisible();
    await expect(search).toBeVisible();
    const [rowBox, stillBox, detailsBox, overviewBox, searchBox, menuBox] =
      await Promise.all(
        [row, still, details, overview, search, menu].map(
          async (part) => (await part.boundingBox())!,
        ),
      );
    // The still keeps its inset from the Next up rail.
    expect(stillBox.x - rowBox.x).toBeGreaterThanOrEqual(8);
    if (width > 720) {
      expect(detailsBox.x).toBeGreaterThan(stillBox.x + stillBox.width);
      expect(overviewBox.x).toBeGreaterThan(stillBox.x + stillBox.width);
      expect(searchBox.x).toBeCloseTo(overviewBox.x, 0);
    } else {
      expect(detailsBox.x).toBeCloseTo(stillBox.x, 0);
      expect(detailsBox.y).toBeGreaterThan(stillBox.y + stillBox.height);
      expect(detailsBox.width).toBeGreaterThan(rowBox.width - 20);
      expect(overviewBox.x).toBeCloseTo(stillBox.x, 0);
      expect(overviewBox.y).toBeGreaterThan(detailsBox.y + detailsBox.height);
      expect(overviewBox.width).toBeGreaterThan(rowBox.width - 20);
      expect(searchBox.x).toBeCloseTo(stillBox.x, 0);
      expect(searchBox.y).toBeGreaterThan(menuBox.y + menuBox.height);
    }
  }
  expect(errors).toEqual([]);
});

test('episode rows show stills, mark seasons watched and search Sonarr', async ({
  page,
}) => {
  const errors = track(page);
  await page.goto('/#library/shows/show-0');
  await page.getByRole('tab', { name: 'Season 2' }).click();
  const list = page.getByRole('list', { name: 'Season 2 episodes' });
  await expect(list.locator('img').first()).toHaveAttribute(
    'src',
    /\/mock-art\/video\//,
  );
  const missing = list
    .getByRole('listitem')
    .filter({ has: page.locator('[data-title-status="missing"]') });

  // Interactive search lists Sonarr's releases, rejected ones on request.
  await missing.getByRole('button', { name: 'Interactive search…' }).click();
  const dialog = page.getByRole('dialog', {
    name: /^Interactive search · S02E05/,
  });
  await expect(dialog.getByText('Best match')).toBeVisible();
  await expect(dialog).toContainText('1 rejected hidden');
  await dialog.getByText('Show rejected').click();
  await expect(
    dialog.getByText('720p HDTV is not wanted in profile HD-1080p'),
  ).toBeVisible();
  await dialog
    .getByRole('button', { name: /^Download: Show\.S02E05\.1080p/ })
    .click();
  await expect(page.getByText('Sent to the download client.')).toBeVisible();
  await expect(dialog).toHaveCount(0);

  await page.getByRole('button', { name: 'Search missing' }).click();
  await expect(
    page.getByText('Sonarr is searching for 1 missing episode.'),
  ).toBeVisible();
  await missing.getByRole('button', { name: /^More actions for / }).click();
  const menu = page.getByRole('menu');
  await expect(
    menu.getByRole('menuitem', { name: 'Automatic search' }),
  ).toBeVisible();
  await expect(
    menu.getByRole('menuitemcheckbox', { name: 'Monitored' }),
  ).toHaveAttribute('aria-checked', 'true');
  await expect(menu.getByText(/^Last searched /)).toBeVisible();
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'Mark season watched' }).click();
  await expect(
    page.getByRole('button', { name: 'Mark season unwatched' }),
  ).toBeVisible();
  await expect(
    list.getByRole('button', { name: /^Watched: / }).first(),
  ).toHaveAttribute('aria-pressed', 'true');

  // Members mark what they watched but see none of Sonarr's actions.
  await view(page, 'user');
  await page.goto('/#library/shows/show-0');
  await page.getByRole('tab', { name: 'Season 2' }).click();
  await expect(
    page.getByRole('button', { name: 'Search missing' }),
  ).toHaveCount(0);
  await expect(
    page.getByRole('button', { name: 'Interactive search…' }),
  ).toHaveCount(0);
  await page.getByRole('tab', { name: 'Season 1' }).click();
  await page
    .getByRole('list', { name: 'Season 1 episodes' })
    .getByRole('button', { name: 'More actions for The Signal', exact: true })
    .click();
  await page.getByRole('menuitem', { name: 'Mark watched up to here' }).click();
  await expect(
    page.getByText('Marked watched up to this episode.'),
  ).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Season 1' })).toHaveAttribute(
    'title',
    '4 of 4 episodes available · 3 watched',
  );
  await page.getByRole('button', { name: 'Unwatched 1' }).click();
  await expect(
    page.getByRole('list', { name: 'Season 1 episodes' }).getByRole('listitem'),
  ).toHaveCount(1);
  expect(errors).toEqual([]);
});

test('a show opens where watching goes on and its tabs show what is on disk', async ({
  page,
}) => {
  const errors = track(page);
  const tab = (name: string) => page.getByRole('tab', { name });
  const opens = (name: string) =>
    expect(tab(name)).toHaveAttribute('aria-selected', 'true');
  const watch = async (id: string) =>
    expect(
      (
        await page.request.put(`/api/v1/catalog/${id}/state`, {
          data: { watched: true },
        })
      ).ok(),
    ).toBe(true);

  await page.goto('/#library/shows/show-0');
  await opens('Season 1');
  await expect(tab('Season 1')).toHaveAttribute(
    'data-season-files',
    'complete',
  );
  await expect(tab('Season 1')).toContainText('4/4');
  await expect(tab('Season 2')).toHaveAttribute('data-season-files', 'partial');
  await expect(tab('Season 2')).toContainText('4/6');
  await expect(tab('Season 2')).toHaveAttribute(
    'title',
    '4 of 6 episodes available · 1 upcoming · 0 watched',
  );

  // Play and the opened season follow the last watched, past what it skipped.
  await watch('episode-3');
  await page.reload();
  await opens('Season 2');
  await expect(page.getByRole('button', { name: 'Play S2E1' })).toBeVisible();

  // The next episode has no file yet, so Play has to look elsewhere.
  await watch('episode-7');
  await page.reload();
  await opens('Season 2');
  await expect(page.getByRole('button', { name: 'Resume S1E1' })).toBeVisible();

  // A link still names its own season.
  await page.goto('/#library/shows/show-0/season-0/episode-1');
  await opens('Season 1');

  await page.goto('/#library/shows/tmdb%3A47');
  await expect(tab('Season 1')).toHaveAttribute('data-season-files', 'empty');
  await expect(tab('Season 1')).toContainText('0/8');
  await page.goto('/#library/shows/tmdb%3A46');
  await expect(tab('Season 1')).toHaveAttribute(
    'data-season-files',
    'upcoming',
  );
  await expect(tab('Season 1')).not.toContainText('/');
  expect(errors).toEqual([]);
});

test('a season opened past the end of a long strip scrolls into it, not the page', async ({
  page,
}) => {
  const errors = track(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route('**/api/v1/catalog/show-0/seasons?*', async (route) => {
    const response = await route.fetch();
    const [first] = (await response.json()).seasons;
    const seasons = Array.from({ length: 14 }, (_, index) => ({
      ...first,
      number: index + 1,
      title: `Season ${index + 1}`,
      episodes: first.episodes.map((episode: object) => ({
        ...episode,
        season: index + 1,
        watched: index < 11,
        position: null,
      })),
    }));
    const open = new URL(route.request().url()).searchParams.get('open');
    await route.fulfill({ response, json: openedSeasons(seasons, open) });
  });
  await page.goto('/#library/shows/show-0');
  const tab = page.getByRole('tab', { name: 'Season 12', exact: true });
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  const staysInStrip = () =>
    expect
      .poll(() =>
        tab.evaluate((element) => {
          const strip = element.parentElement!.getBoundingClientRect();
          const { left, right } = element.getBoundingClientRect();
          return left >= strip.left && right <= strip.right;
        }),
      )
      .toBe(true);
  await staysInStrip();
  await expect(
    page.getByRole('heading', { level: 1, name: 'Beyond the Horizon' }),
  ).toBeInViewport();

  // A strip that narrows, as on a turning phone, keeps it too.
  await page.setViewportSize({ width: 1440, height: 844 });
  // Resize observers only run with a frame, and two resizes can share one.
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  await staysInStrip();
  await page.setViewportSize({ width: 390, height: 844 });
  await staysInStrip();
  expect(errors).toEqual([]);
});

/** Starts an episode from the title page and returns its player. */
async function playEpisode(page: Page, name: string, title: string) {
  await page.getByRole('button', { name, exact: true }).click();
  const player = page.getByRole('region', { name: 'Media player' });
  const video = player.locator('video');
  await expect(player.getByRole('heading', { name: title })).toBeVisible();
  await expect
    .poll(() =>
      video.evaluate((element: HTMLVideoElement) => element.readyState),
    )
    .toBeGreaterThanOrEqual(2);
  return {
    player,
    upNext: player.getByRole('group', { name: 'Up next' }),
    at: (seconds: number) =>
      video.evaluate((element: HTMLVideoElement, to) => {
        element.currentTime = to;
      }, seconds),
    pause: () => video.evaluate((element: HTMLVideoElement) => element.pause()),
  };
}
/** Replaces an episode's segments, or clears them with `undefined`. */
async function setCredits(page: Page, id: string, credits?: [number, number]) {
  const response = await page.request.put(`/api/v1/catalog/${id}/segments`, {
    data: credits
      ? {
          file_id: `file-${id}`,
          generation: 'preview',
          items: [
            {
              id: 'credits',
              kind: 'Credits',
              start: credits[0],
              end: credits[1],
            },
          ],
        }
      : { file_id: `file-${id}`, generation: 'preview', reset: true },
  });
  expect(response.ok()).toBe(true);
}
// Playback starts, and the position each stopped session reported.
function playbackRequests(page: Page) {
  const starts: string[] = [];
  const stops: number[] = [];
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname;
    if (request.method() !== 'POST') return;
    if (path === '/api/v1/playback')
      starts.push(request.postDataJSON().media_id);
    else if (
      /^\/api\/v1\/playback\/[^/]+\/progress$/.test(path) &&
      request.postDataJSON().state === 'stopped'
    )
      stops.push(request.postDataJSON().position);
  });
  return { starts, stops };
}

test.describe('touch up next', () => {
  test.use({ hasTouch: true, viewport: { width: 390, height: 844 } });

  test('the up next prompt takes taps over the center play button', async ({
    page,
  }) => {
    const errors = track(page);
    const { starts } = playbackRequests(page);
    await page.goto('/#library/shows/show-0');
    const { player, upNext, at } = await playEpisode(
      page,
      'Play episode 4: Homeward',
      'Beyond the Horizon · Homeward',
    );
    await at(79);
    const next = upNext.getByRole('button', {
      name: 'Play S02E01 · First Contact',
      exact: true,
    });
    await expect(next).toBeVisible();
    // Any key reveals the controls, and with them the center button.
    await player.focus();
    await page.keyboard.press('Shift');
    const center = player.locator('.center-playback');
    await expect(center).toHaveCSS('opacity', '1');
    // Tap where the prompt and the center button overlap.
    const prompt = (await next.boundingBox())!;
    const button = (await center.boundingBox())!;
    const left = Math.max(prompt.x, button.x);
    const right = Math.min(prompt.x + prompt.width, button.x + button.width);
    const top = Math.max(prompt.y, button.y);
    const bottom = Math.min(prompt.y + prompt.height, button.y + button.height);
    expect(right).toBeGreaterThan(left);
    expect(bottom).toBeGreaterThan(top);
    await page.touchscreen.tap((left + right) / 2, (top + bottom) / 2);
    await expect(
      player.getByRole('heading', {
        name: 'Beyond the Horizon · First Contact',
      }),
    ).toBeVisible({ timeout: 5000 });
    await expect.poll(() => starts).toEqual(['episode-3', 'episode-4']);
    expect(errors).toEqual([]);
  });
});

test('a finishing episode offers the next one from its credits, across seasons, until canceled', async ({
  page,
}, info) => {
  const errors = track(page);
  const { starts, stops } = playbackRequests(page);
  await page.goto('/#library/shows/show-0');
  const { player, upNext, at } = await playEpisode(
    page,
    'Play episode 4: Homeward',
    'Beyond the Horizon · Homeward',
  );
  // The sample's credits start at 1:20, after the last 30 seconds begin.
  await at(70);
  await expect(
    player.getByRole('slider', { name: 'Playback position' }),
  ).toHaveAttribute('aria-valuetext', /^1:1\d of 1:30/);
  await expect(upNext).toHaveCount(0);
  await at(79);
  await expect(
    upNext.getByRole('button', {
      name: 'Play S02E01 · First Contact',
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    player.getByRole('button', { name: 'Skip credits' }),
  ).toHaveCount(0);
  await page.screenshot({ path: info.outputPath('up-next.png') });
  // The countdown starts the next season through the usual playback start, and
  // the finished episode reports its end.
  await at(88);
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · First Contact' }),
  ).toBeVisible({ timeout: 20_000 });
  await expect.poll(() => starts).toEqual(['episode-3', 'episode-4']);
  expect([...new Set(stops)]).toEqual([90]);

  await expect(
    player.getByRole('slider', { name: 'Playback position' }),
  ).toHaveAttribute('aria-valuetext', /^0:0\d of 1:30/);
  await at(79);
  await upNext.getByRole('button', { name: 'Cancel autoplay' }).click();
  await expect(upNext).toHaveCount(0);
  await expect(
    player.getByRole('button', { name: 'Skip credits' }),
  ).toHaveCount(0);
  await at(88);
  await expect(
    player.getByRole('button', { name: 'Play', exact: true }),
  ).toBeVisible();
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · First Contact' }),
  ).toBeVisible();
  expect(starts).toEqual(['episode-3', 'episode-4']);

  // Credits a scene follows keep their skip, and the next episode waits for them.
  await setCredits(page, 'episode-5', [60, 80]);
  await setCredits(page, 'episode-6');
  await page.getByRole('tab', { name: 'Season 2' }).click();
  const scene = await playEpisode(
    page,
    'Play episode 2: The Crossing',
    'Beyond the Horizon · The Crossing',
  );
  await scene.at(61);
  const skip = player.getByRole('button', { name: 'Skip credits' });
  await expect(skip).toBeVisible();
  await expect(upNext).toHaveCount(0);
  await skip.click();
  await expect(
    upNext.getByRole('button', {
      name: 'Play S02E03 · The Signal',
      exact: true,
    }),
  ).toBeVisible();
  await scene.at(88);
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · The Signal' }),
  ).toBeVisible({ timeout: 20_000 });
  // Without segments, the next episode is offered for the last 30 seconds.
  await expect(
    player.getByRole('slider', { name: 'Playback position' }),
  ).toHaveAttribute('aria-valuetext', /^0:0\d of 1:30/);
  await scene.at(55);
  await expect(
    player.getByRole('slider', { name: 'Playback position' }),
  ).toHaveAttribute('aria-valuetext', /^0:5\d of 1:30/);
  await expect(upNext).toHaveCount(0);
  await scene.at(61);
  await expect(
    upNext.getByRole('button', { name: 'Play S02E04 · Homeward', exact: true }),
  ).toHaveText(/^S02E04 · Homeward\s*2\d$/);
  await scene.at(86);
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · Homeward' }),
  ).toBeVisible({ timeout: 20_000 });
  await expect
    .poll(() => starts)
    .toEqual(['episode-3', 'episode-4', 'episode-5', 'episode-6', 'episode-7']);
  expect(errors).toEqual([]);
});

test('the last episode keeps its credits skip, and automatic credits skips go to the next episode or, without autoplay, its prompt', async ({
  page,
}) => {
  const errors = track(page);
  const { starts, stops } = playbackRequests(page);
  await page.goto('/#library/shows/show-0');
  await page.getByRole('tab', { name: 'Season 2' }).click();
  // Sonarr's later episodes have no file, so nothing follows the fourth.
  const last = await playEpisode(
    page,
    'Play episode 4: Homeward',
    'Beyond the Horizon · Homeward',
  );
  await last.at(79);
  await expect(
    last.player.getByRole('button', { name: 'Skip credits' }),
  ).toBeVisible();
  await expect(last.upNext).toHaveCount(0);

  expect(
    (
      await page.request.put('/api/v1/me/segments', {
        data: {
          Intro: 'Ask',
          Recap: 'Ask',
          Credits: 'Auto',
          Preview: 'Ignore',
        },
      })
    ).ok(),
  ).toBe(true);
  const { player, at } = await playEpisode(
    page,
    'Play episode 3: The Signal',
    'Beyond the Horizon · The Signal',
  );
  await at(78);
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · Homeward' }),
  ).toBeVisible();
  await expect
    .poll(() => starts)
    .toEqual(['episode-7', 'episode-6', 'episode-7']);
  // Moving on at the credits, before 90%, still finishes the episode.
  await expect.poll(() => stops.at(-1)).toBe(90);

  // Credits a scene follows still skip to the scene, which plays.
  await setCredits(page, 'episode-4', [60, 80]);
  const scene = await playEpisode(
    page,
    'Play episode 1: First Contact',
    'Beyond the Horizon · First Contact',
  );
  await scene.at(58);
  await expect(
    player.getByRole('slider', { name: 'Playback position' }),
  ).toHaveAttribute('aria-valuetext', /^1:2\d of 1:30/);
  await scene.pause();
  await expect(
    player.getByRole('heading', { name: 'Beyond the Horizon · First Contact' }),
  ).toBeVisible();
  expect(starts).toEqual(['episode-7', 'episode-6', 'episode-7', 'episode-4']);

  // Without autoplay the credits still skip, and the prompt waits to be chosen.
  expect(
    (
      await page.request.put('/api/v1/playback/preferences', {
        data: { autoplay: false },
      })
    ).ok(),
  ).toBe(true);
  const manual = await playEpisode(
    page,
    'Play episode 2: The Crossing',
    'Beyond the Horizon · The Crossing',
  );
  await manual.at(78);
  await expect(
    manual.player.getByRole('button', { name: 'Play', exact: true }),
  ).toBeVisible();
  const next = manual.upNext.getByRole('button', {
    name: 'Play S02E03 · The Signal',
    exact: true,
  });
  await expect(next).toHaveText('S02E03 · The Signal');
  await expect(
    manual.player.getByRole('heading', {
      name: 'Beyond the Horizon · The Crossing',
    }),
  ).toBeVisible();
  expect(starts).toEqual([
    'episode-7',
    'episode-6',
    'episode-7',
    'episode-4',
    'episode-5',
  ]);
  await next.click();
  await expect
    .poll(() => starts)
    .toEqual([
      'episode-7',
      'episode-6',
      'episode-7',
      'episode-4',
      'episode-5',
      'episode-6',
    ]);
  expect(errors).toEqual([]);
});

test('a season reads its episodes when its tab is chosen', async ({ page }) => {
  const errors = track(page);
  const reads: (string | null)[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (url.pathname.endsWith('/seasons'))
      reads.push(url.searchParams.get('open'));
  });
  await page.goto('/#library/shows/show-0');
  const tab = (name: string) => page.getByRole('tab', { name, exact: false });
  const episodes = (season: number) =>
    page.getByRole('list', { name: `Season ${season} episodes` });
  await expect(episodes(1)).toBeVisible();
  expect(reads).toEqual(['next']);
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/seasons?open=2', async (route) => {
    await held;
    await route.continue();
  });
  // The tab answers at once, and the season shown stays until the other arrives.
  await tab('Season 2').click();
  await expect(tab('Season 2')).toHaveAttribute('aria-selected', 'true');
  await expect(episodes(1)).toBeVisible();
  release();
  await expect(episodes(2)).toBeVisible();
  // Read once, a season opens again by itself.
  await tab('Season 1').click();
  await expect(episodes(1)).toBeVisible();
  expect(reads).toEqual(['next', '2']);
  expect(errors).toEqual([]);
});
