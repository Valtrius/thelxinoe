import { expect, test, type Page } from '@playwright/test';
import { closePlayer } from './helpers/player';
import { installServerEvents, installUiFixture } from './helpers/ui-fixture';

const video = (id: string, title: string, position = 0, last_played = 0) => ({
  videoId: id,
  channelId: 'subscribed',
  channelName: 'Channel',
  title,
  publishedAt: '2026-10-03T10:00:00Z',
  durationSeconds: 600,
  broadcastState: 'none',
  isLive: false,
  isUpcoming: false,
  isLiveReplay: false,
  positionSeconds: position,
  watchedPercentage: position / 6,
  isWatched: false,
  availabilityStatus: 'available',
  last_played,
  thumbnailUrl: null as string | null,
});

for (const density of [1, 2]) {
  test.describe(`Artwork at ${density}x density`, () => {
    test.use({ deviceScaleFactor: density });
    test('Home requests one size matching its card instead of the full image', async ({
      page,
    }) => {
      const { data } = await homeFixture(page);
      data.youtube.continue_watching[0].thumbnailUrl =
        '/api/v1/online/youtube/videos/abcdefghijk/artwork?grant=stable';
      const requested: number[] = [];
      await page.route(
        '**/api/v1/online/youtube/videos/*/artwork?*',
        async (route) => {
          const width = Number(
            new URL(route.request().url()).searchParams.get('width'),
          );
          requested.push(width);
          await route.fulfill({
            contentType: 'image/svg+xml',
            body: `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${(width * 9) / 16}"><rect width="100%" height="100%" fill="#555"/></svg>`,
          });
        },
      );
      await page.goto('/');
      const image = page.locator(
        '[data-layout-key="home-continue:youtube:abcdefghijk"] button img',
      );
      await expect(image).toBeVisible();
      await expect
        .poll(() =>
          image.evaluate((img) => (img as HTMLImageElement).naturalWidth),
        )
        .toBeGreaterThan(0);
      expect(requested).toEqual([density === 1 ? 320 : 640]);
    });
    test('Home selects a library card variant instead of the original', async ({
      page,
    }) => {
      const { data } = await homeFixture(page);
      Object.assign(data.library.continue_watching[0], {
        artwork_url: '/api/v1/catalog/movie/artwork?grant=stable',
      });
      const requested = new Set<number>();
      await page.route('**/api/v1/catalog/movie/artwork?*', async (route) => {
        const width = Number(
          new URL(route.request().url()).searchParams.get('width'),
        );
        requested.add(width);
        await route.fulfill({
          contentType: 'image/svg+xml',
          body: `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${width * 1.5}"><rect width="100%" height="100%" fill="#555"/></svg>`,
        });
      });
      await page.goto('/');
      const image = page.locator(
        '[data-layout-key="home-continue:movie"] img[data-art]',
      );
      await expect(image).toBeVisible();
      await expect
        .poll(() =>
          image.evaluate((img) => (img as HTMLImageElement).naturalWidth),
        )
        .toBeGreaterThan(0);
      expect([...requested]).toEqual([density === 1 ? 350 : 1000]);
    });
  });
}

// Finished once none of Home's sources is being read.
const homeSettled = (page: Page) =>
  expect(
    page.locator('[data-page-content] [aria-busy]').first(),
  ).toHaveAttribute('aria-busy', 'false');

async function homeFixture(page: Page) {
  const fixture = await installUiFixture(page, {
    section: 'Home',
    preserveNavigation: true,
  });
  const events = await installServerEvents(page);
  const data = {
    library: {
      continue_watching: [
        {
          id: 'movie',
          kind: 'movie',
          title: 'Film',
          available: true,
          position: 120,
          duration: 600,
          fileId: 'edition-file',
          last_played: 200,
        },
      ],
      next_up: [
        {
          id: 'episode',
          kind: 'episode',
          title: 'Next episode',
          show_title: 'Series',
          available: true,
        },
      ],
      watch_later: [
        { id: 'saved', kind: 'movie', title: 'Saved film', available: true },
      ],
      favorites: [
        {
          id: 'favorite',
          kind: 'show',
          title: 'Favorite series',
          available: true,
        },
      ],
    },
    youtube: {
      continue_watching: [video('abcdefghijk', 'Direct-link video', 80, 300)],
      next_up: [video('lmnopqrstuv', 'New subscription upload')],
    },
    providers: { youtube: true, twitch: true, kick: true },
    connected: true,
    twitchFailed: false,
    kick: [
      {
        slug: 'tracked',
        display_name: 'Kick channel',
        title: 'Kick show',
        live: true,
        category: 'Games',
        viewers: 900,
        updated_at: Math.floor(Date.now() / 1000),
        error: null,
        started_at: new Date().toISOString(),
      },
    ],
  };
  await page.route('**/api/v1/me/home?*', (route) =>
    route.fulfill({ json: data.library }),
  );
  await page.route('**/api/v1/online/providers', (route) =>
    route.fulfill({ json: data.providers }),
  );
  for (const platform of ['youtube', 'twitch'])
    await page.route(`**/api/v1/online/${platform}`, (route) =>
      route.fulfill({
        json: {
          configured: true,
          account: { status: data.connected ? 'connected' : 'disconnected' },
          sync: { last_complete: Math.floor(Date.now() / 1000), error: null },
        },
      }),
    );
  await page.route('**/api/v1/online/youtube/home?*', (route) =>
    route.fulfill({ json: data.youtube }),
  );
  await page.route('**/api/v1/online/twitch/feed?*', (route) =>
    data.twitchFailed
      ? route.fulfill({
          status: 503,
          json: { error: { message: 'Twitch is unavailable' } },
        })
      : route.fulfill({
          json: {
            items: [
              {
                id: 'twitch-id',
                login: 'followed',
                display_name: 'Twitch channel',
                title: 'Twitch show',
                category: 'Games',
                viewers: 2100,
                started_at: new Date().toISOString(),
                fetched_at: Math.floor(Date.now() / 1000),
              },
            ],
          },
        }),
  );
  await page.route('**/api/v1/online/kick*', (route) =>
    route.fulfill({
      json: {
        connected: data.connected,
        configured: true,
        items: data.kick,
      },
    }),
  );
  return { fixture, data, events };
}

test('Home defers hidden refreshes and only reloads YouTube for progress events', async ({
  page,
}) => {
  const { fixture } = await homeFixture(page);
  const paths = [
    '/me/home',
    '/online/youtube/home',
    '/online/twitch/feed',
    '/online/kick',
  ];
  const counts = Object.fromEntries(paths.map((path) => [path, 0]));
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname.replace('/api/v1', '');
    if (path in counts) counts[path]++;
  });
  await page.goto('/');
  await expect(
    page.getByRole('button', { name: 'Watch Kick channel', exact: true }),
  ).toBeVisible();
  await expect.poll(() => Object.values(counts)).toEqual([1, 1, 1, 1]);
  await page.clock.install();
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: true,
    });
    document.dispatchEvent(new Event('visibilitychange'));
    for (let i = 0; i < 10; i++)
      window.dispatchEvent(
        new CustomEvent('thelxinoe-youtube-progress', {
          detail: { videoId: 'abcdefghijk' },
        }),
      );
  });
  await page.clock.runFor(180_000);
  expect(Object.values(counts)).toEqual([1, 1, 1, 1]);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: false,
    });
    document.dispatchEvent(new Event('visibilitychange'));
    window.dispatchEvent(new Event('focus'));
  });
  await expect.poll(() => Object.values(counts)).toEqual([2, 2, 2, 2]);
  // Finish the requests before sending a new progress notification.
  await homeSettled(page);
  await page.evaluate(() =>
    window.dispatchEvent(
      new CustomEvent('thelxinoe-youtube-progress', {
        detail: { videoId: 'abcdefghijk' },
      }),
    ),
  );
  await expect.poll(() => Object.values(counts)).toEqual([2, 3, 2, 2]);
  await homeSettled(page);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home combines progress, subscription uploads and live channels on desktop and mobile', async ({
  page,
}, testInfo) => {
  const { fixture, data } = await homeFixture(page);
  // One more than a phone row holds, so that rail scrolls there.
  data.youtube.continue_watching.push(
    video('wxyzabcdefg', 'Earlier video', 30, 100),
  );
  await page.goto('/');
  await expect(page.locator('.page-header h1')).toHaveText('Home');
  const nav = page.getByRole('navigation', { name: 'Main navigation' });
  expect(
    (await nav.getByRole('link').allTextContents())
      .slice(0, 2)
      .map((s) => s.trim()),
  ).toEqual(['Home', 'Discover']);
  const resume = page.getByRole('region', {
    name: 'Continue watching',
    exact: true,
  });
  await expect(resume.locator('h3')).toHaveText([
    'Direct-link video',
    'Film',
    'Earlier video',
  ]);
  await expect(
    page.getByRole('region', { name: 'YouTube subscriptions', exact: true }),
  ).toContainText('New subscription upload');
  const live = page.getByRole('region', { name: 'Live now', exact: true });
  await expect(live.locator('h3')).toHaveText([
    'Twitch channel',
    'Kick channel',
  ]);
  await expect(live).toContainText('Twitch');
  await expect(live).toContainText('Kick');
  for (const width of [1440, 1280, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.locator('.workspace-scroll').evaluate((node) => {
      node.scrollTop = 0;
    });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    if (width > 390)
      await expect(
        resume.getByRole('button', { name: 'Next Continue watching' }),
      ).toHaveCount(0);
    else {
      await expect(
        resume.getByRole('button', { name: 'Previous Continue watching' }),
      ).toBeDisabled();
      await expect(
        resume.getByRole('button', { name: 'Next Continue watching' }),
      ).toBeEnabled();
      await expect(
        page
          .getByRole('region', { name: 'Next up', exact: true })
          .getByRole('button', { name: 'Next Next up' }),
      ).toHaveCount(0);
    }
    const path = testInfo.outputPath(`home-${width}.png`);
    await page.screenshot({ path, fullPage: true, animations: 'disabled' });
    await testInfo.attach(`home-${width}`, { path, contentType: 'image/png' });
    for (const label of ['Live now', 'Favorites']) {
      await page
        .getByRole('region', { name: label, exact: true })
        .scrollIntoViewIfNeeded();
      const shelfPath = testInfo.outputPath(
        `home-${width}-${label.toLowerCase().replaceAll(' ', '-')}.png`,
      );
      await page.screenshot({
        path: shelfPath,
        fullPage: true,
        animations: 'disabled',
      });
      await testInfo.attach(`home-${width}-${label}`, {
        path: shelfPath,
        contentType: 'image/png',
      });
    }
  }
  const next = resume.getByRole('button', { name: 'Next Continue watching' });
  const previous = resume.getByRole('button', {
    name: 'Previous Continue watching',
  });
  await next.click();
  await expect(next).toBeDisabled();
  await expect(previous).toBeEnabled();
  await expect
    .poll(() =>
      resume.locator('.grid-flow-col').evaluate((node) => node.scrollLeft),
    )
    .toBeGreaterThan(0);
  await previous.click();
  await expect(previous).toBeDisabled();
  await expect(next).toBeEnabled();
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home hides empty sections and disconnected caches while source failures remain independent', async ({
  page,
}, testInfo) => {
  const { fixture, data, events } = await homeFixture(page);
  data.twitchFailed = true;
  await page.goto('/');
  await expect(
    page.getByRole('region', { name: 'Continue watching', exact: true }),
  ).toContainText('Film');
  await expect(
    page.getByRole('region', { name: 'Live now', exact: true }),
  ).toContainText('Kick channel');
  await expect(page.getByText(/Twitch is unavailable/)).toBeVisible();
  await expect.poll(events.connected).toBe(true);
  data.library = {
    continue_watching: [],
    next_up: [],
    watch_later: [],
    favorites: [],
  };
  events.send('catalog.changed');
  await expect(
    page.getByRole('region', { name: 'YouTube subscriptions', exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole('heading', { name: 'Next up', exact: true }),
  ).toHaveCount(0);
  await page.screenshot({
    path: testInfo.outputPath('home-youtube-only.png'),
    fullPage: true,
    animations: 'disabled',
  });
  data.connected = false;
  events.send('online.account.changed');
  for (const title of [
    'Continue watching',
    'Next up',
    'YouTube subscriptions',
    'Live now',
    'Watch later',
    'Favorites',
  ])
    await expect(
      page.getByRole('region', { name: title, exact: true }),
    ).toHaveCount(0);
  await expect(
    page.getByRole('navigation', { name: 'Browse media' }),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath('home-empty.png'),
    fullPage: true,
  });
  data.providers = { youtube: false, twitch: false, kick: false };
  const requested: string[] = [];
  page.on('request', (request) => {
    if (
      /\/online\/(youtube|twitch|kick)(\/|$)/.test(
        new URL(request.url()).pathname,
      )
    )
      requested.push(request.url());
  });
  await page.reload();
  await expect(
    page.getByRole('navigation', { name: 'Browse media' }),
  ).toBeVisible();
  expect(requested).toEqual([]);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home actions preserve resume positions and local editions, and launch live streams', async ({
  page,
}, testInfo) => {
  const { fixture } = await homeFixture(page);
  const launches: { media_id: string; file_id?: string; position?: number }[] =
    [];
  await page.route('**/api/v1/catalog/*/playback', (route) =>
    route.fulfill({
      json: {
        sources: [],
        progress: [],
        watched: false,
        preferences: {
          quality: 'auto',
          audio_language: 'eng',
          subtitle_language: 'eng',
          subtitles: false,
          replay_gain: 'track',
        },
      },
    }),
  );
  await page.route('**/api/v1/playback', (route) => {
    launches.push(route.request().postDataJSON());
    return route.fulfill({
      status: 503,
      json: { error: { message: 'Playback fixture unavailable' } },
    });
  });
  await page.goto('/');
  for (const [region, title, expected, name] of [
    [
      'Continue watching',
      'Film',
      { media_id: 'movie', file_id: 'edition-file', position: 120 },
      undefined,
    ],
    [
      'Continue watching',
      'Direct-link video',
      { media_id: 'youtube:abcdefghijk', position: 80 },
      'Resume from 1:20: Direct-link video',
    ],
    [
      'YouTube subscriptions',
      'New subscription upload',
      { media_id: 'youtube:lmnopqrstuv', position: 0 },
      'Play: New subscription upload',
    ],
  ] as const) {
    const card = page
      .getByRole('region', { name: region, exact: true })
      .locator('article')
      .filter({ has: page.getByRole('heading', { name: title, exact: true }) });
    await (
      name
        ? card.getByRole('button', { name, exact: true })
        : card.locator('.card-primary')
    ).click();
    await expect.poll(() => launches.at(-1)).toMatchObject(expected);
    await closePlayer(page);
  }
  await page
    .getByRole('button', { name: 'Watch Twitch channel', exact: true })
    .click();
  await expect
    .poll(() => launches.at(-1))
    .toMatchObject({ media_id: 'twitch:twitch-id' });
  await closePlayer(page);
  await page
    .getByRole('button', { name: 'Watch Kick channel', exact: true })
    .click();
  await expect
    .poll(() => launches.at(-1))
    .toMatchObject({ media_id: 'kick:tracked' });
  await page.screenshot({ path: testInfo.outputPath('home-live-launch.png') });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home YouTube cards restart videos and mark them watched with undo', async ({
  page,
}) => {
  const { fixture, data } = await homeFixture(page);
  const inProgress = data.youtube.continue_watching;
  const marks: { videoId: string; watched: boolean; position?: number }[] = [];
  const launches: { media_id: string; position?: number }[] = [];
  await page.route('**/api/v1/online/youtube/videos/*', (route) => {
    const videoId = new URL(route.request().url()).pathname.split('/').at(-1)!;
    const { watched, position } = route.request().postDataJSON();
    marks.push({ videoId, watched, position });
    data.youtube.continue_watching = watched ? [] : inProgress;
    return route.fulfill({ json: { saved: true } });
  });
  await page.route('**/api/v1/catalog/*/playback', (route) =>
    route.fulfill({
      json: {
        sources: [],
        progress: [],
        watched: false,
        preferences: {
          quality: 'auto',
          audio_language: 'eng',
          subtitle_language: 'eng',
          subtitles: false,
          replay_gain: 'track',
        },
      },
    }),
  );
  await page.route('**/api/v1/playback', (route) => {
    launches.push(route.request().postDataJSON());
    return route.fulfill({
      status: 503,
      json: { error: { message: 'Playback fixture unavailable' } },
    });
  });
  await page.goto('/');
  const card = page.locator(
    '[data-layout-key="home-continue:youtube:abcdefghijk"]',
  );
  const actions = card.getByRole('button', {
    name: 'More actions for Direct-link video',
    exact: true,
  });
  const menuItem = (name: string) =>
    page.getByRole('button', { name, exact: true });
  await card.hover();
  await actions.click();
  for (const name of [
    'Play from beginning',
    'Mark watched',
    'Copy YouTube URL',
    'Open in browser',
  ])
    await expect(menuItem(name)).toBeVisible();
  await menuItem('Play from beginning').click();
  await expect
    .poll(() => launches.at(-1))
    .toMatchObject({ media_id: 'youtube:abcdefghijk', position: 0 });
  await closePlayer(page);

  await card.hover();
  await actions.click();
  await menuItem('Mark watched').click();
  await expect(card).toHaveCount(0);
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(card).toBeVisible();
  expect(marks).toEqual([
    { videoId: 'abcdefghijk', watched: true },
    { videoId: 'abcdefghijk', watched: false, position: 80 },
  ]);

  const upload = page
    .getByRole('region', { name: 'YouTube subscriptions', exact: true })
    .locator('article');
  await upload.hover();
  await upload
    .getByRole('button', {
      name: 'More actions for New subscription upload',
      exact: true,
    })
    .click();
  await menuItem('Mark watched').click();
  await expect
    .poll(() => marks.at(-1))
    .toEqual({ videoId: 'lmnopqrstuv', watched: true });
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home YouTube cards follow downloads and progress like the YouTube page', async ({
  page,
}) => {
  const { fixture, data, events } = await homeFixture(page);
  data.youtube.continue_watching[0].channelThumbnailUrl = '/avatar.png';
  await page.route('**/avatar.png', (route) =>
    route.fulfill({
      contentType: 'image/svg+xml',
      body: '<svg xmlns="http://www.w3.org/2000/svg" width="36" height="36"/>',
    }),
  );
  await page.goto('/');
  await expect.poll(events.connected).toBe(true);
  const resuming = page.locator('article[data-video-id="abcdefghijk"]');
  const upload = page.locator('article[data-video-id="lmnopqrstuv"]');

  await expect(resuming.locator('img[src$="/avatar.png"]')).toBeVisible();
  // Only the row that mixes media names YouTube, and only with its logo.
  await expect(resuming.locator('> div').last().locator('svg')).toHaveCount(1);
  await expect(upload.locator('> div').last().locator('svg')).toHaveCount(0);
  await expect(resuming).not.toContainText(/youtube/i);
  await expect(upload).not.toContainText(/youtube/i);
  await expect(resuming).toContainText('10:00');
  await expect(resuming).toContainText('1:20');

  const download = { video_id: 'lmnopqrstuv', total_bytes: 200 };
  events.send('online.download.progress', {
    ...download,
    state: 'downloading',
    downloaded_bytes: 100,
    media_kind: 'video',
  });
  await expect(upload).toContainText('Downloading video 50%');
  events.send('online.download.progress', {
    ...download,
    state: 'ready',
    size: 200,
    downloaded_bytes: 200,
    width: 1920,
    height: 1080,
    frame_rate: 30,
  });
  await expect(upload).toContainText('1080p30');

  const report = {
    id: 'session',
    state: 'playing',
    position: 150,
    duration: 600,
  };
  events.send('playback.changed', {
    ...report,
    media_id: 'youtube:abcdefghijk',
  });
  await expect(resuming).toContainText('2:30');
  const film = page.locator('article[data-layout-key="home-continue:movie"]');
  await expect(film).toContainText('2:00');
  events.send('playback.changed', { ...report, media_id: 'movie' });
  await expect(film).toContainText('2:30');
  const episode = page.locator('article[data-layout-key="home-next:episode"]');
  await expect(episode).not.toContainText('2:30');
  events.send('playback.changed', { ...report, media_id: 'episode' });
  await expect(episode).toContainText('2:30');
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home library cards show their kind as an icon instead of a word', async ({
  page,
}) => {
  const { fixture } = await homeFixture(page);
  await page.goto('/');
  for (const key of ['home-continue:movie', 'home-next:episode']) {
    const body = page.locator(`article[data-layout-key="${key}"] .tile-body`);
    await expect(body.locator('svg')).toBeVisible();
    await expect(body.locator('p')).toHaveCount(0);
  }
  await expect(
    page.locator(
      'article[data-layout-key="home-Watch later:saved"] .tile-body p',
    ),
  ).toHaveText('movie');
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('Home and Discover preserve default, saved and detail-link navigation', async ({
  page,
}) => {
  const { fixture } = await homeFixture(page);
  await page.addInitScript(() => {
    if (!sessionStorage.getItem('home-navigation-started')) {
      localStorage.removeItem('thelxinoe::layout-fixture:navigation');
      sessionStorage.setItem('home-navigation-started', '1');
    }
  });
  await page.route('**/api/v1/seerr/movie/11', (route) =>
    route.fulfill({
      json: { id: 11, title: 'Linked movie', mediaType: 'movie' },
    }),
  );
  await page.route('**/api/v1/seerr/movie/11/recommendations', (route) =>
    route.fulfill({ json: { results: [], totalPages: 1 } }),
  );
  await page.route(/\/api\/v1\/seerr\/profiles\/movie(?:\?|$)/, (route) =>
    route.fulfill({ json: { locked: false, items: [] } }),
  );
  await page.goto('/');
  await expect(page.locator('.page-header h1')).toHaveText('Home');
  await page
    .getByRole('navigation', { name: 'Main navigation' })
    .getByRole('link', { name: 'Discover', exact: true })
    .click();
  await expect(page.locator('.page-header h1')).toHaveText('Discover');
  await page.reload();
  await expect(page.locator('.page-header h1')).toHaveText('Discover');
  await page.getByRole('link', { name: 'Thelxinoe home' }).click();
  await expect(page.locator('.page-header h1')).toHaveText('Home');
  // Title pages read Seerr's status before its details.
  await page.route('**/api/v1/seerr/status', (route) =>
    route.fulfill({ json: { configured: true, ready: true } }),
  );
  await page.route('**/api/v1/seerr/discover/**', (route) =>
    route.fulfill({ json: { results: [], page: 1, totalPages: 1 } }),
  );
  await page.goto('/?section=Movies#discover/movie/11');
  await expect(page.locator('.page-header h1')).toHaveText('Discover');
  await expect(page.getByText('Linked movie', { exact: true })).toBeVisible();
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('a row reads more cards as its end comes near', async ({ page }) => {
  const { fixture } = await homeFixture(page);
  const reads: number[] = [];
  await page.route('**/api/v1/me/home?*', (route) => {
    const limit = Number(
      new URL(route.request().url()).searchParams.get('limit'),
    );
    reads.push(limit);
    return route.fulfill({
      json: {
        continue_watching: [],
        next_up: [],
        watch_later: Array.from({ length: Math.min(limit, 50) }, (_, i) => ({
          id: `saved-${i}`,
          kind: 'movie',
          title: `Saved film ${i}`,
          available: true,
        })),
        favorites: [],
      },
    });
  });
  await page.goto('/');
  const row = page.getByRole('region', { name: 'Watch later' });
  const card = (index: number) =>
    row.getByText(`Saved film ${index}`, { exact: true });
  await expect(card(19)).toBeAttached();
  await homeSettled(page);
  expect(reads).toEqual([20]);
  await card(19).scrollIntoViewIfNeeded();
  await expect(card(39)).toBeAttached();
  await card(39).scrollIntoViewIfNeeded();
  await expect(card(49)).toBeAttached();
  await card(49).scrollIntoViewIfNeeded();
  await homeSettled(page);
  expect(reads).toEqual([20, 40, 80]);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});
