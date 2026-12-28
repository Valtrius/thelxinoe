import { expect, test, type Page } from '@playwright/test';
import { installDensityData } from '../scripts/density-fixtures.mjs';
import {
  finishAnimations,
  pauseAnimations,
  seekAnimations,
} from './helpers/paused-animations';
import { installUiFixture } from './helpers/ui-fixture';

async function openLargeLibrary(page: Page) {
  await installUiFixture(page, { section: 'Movies' });
  await page.route('**/api/v1/catalog?**', (route) =>
    route.fulfill({
      json: {
        items: Array.from({ length: 200 }, (_, index) => ({
          id: `movie-${index}`,
          kind: 'movie',
          title: `Movie ${index}`,
          available: true,
          year: 2026,
        })),
        total: 200,
      },
    }),
  );
  await page.goto('/');
  await expect(page.locator('[data-page-content]')).toHaveAttribute(
    'data-page-phase',
    'idle',
  );
  await expect(page.locator('.library-tile')).toHaveCount(200);
}

const grid = '[data-card-grid]';

const settled = (page: Page) =>
  expect
    .poll(() =>
      page
        .locator(grid)
        .evaluate((node) => !node.style.scale && !node.getAnimations().length),
    )
    .toBe(true);

const place = (page: Page) =>
  page.locator(grid).evaluate((node) => {
    const scroller = node.closest('[data-feed-scroll]')!;
    const { top } = scroller.getBoundingClientRect();
    const card = [...node.children].find(
      (child) => child.getBoundingClientRect().bottom > top,
    ) as HTMLElement;
    const rect = card.getBoundingClientRect();
    return {
      key: card.dataset.layoutKey,
      hidden: (top - rect.top) / rect.height,
      height: scroller.scrollHeight,
    };
  });

test('only the cards near the screen have their content rendered', async ({
  page,
}) => {
  await openLargeLibrary(page);
  const cards = page.locator('.library-tile');
  await expect(cards.first().locator('.card-primary')).toBeVisible();
  await expect(cards.last().locator('.card-primary')).toBeHidden();
  await cards.last().scrollIntoViewIfNeeded();
  await expect(cards.last().locator('.card-primary')).toBeVisible();
  await expect(cards.first().locator('.card-primary')).toBeHidden();
});

for (const [service, card] of [
  ['Twitch', '[data-stream-id]'],
  ['Kick', '[data-channel-slug]'],
])
  test(`${service} renders only the channels near the screen`, async ({
    page,
  }) => {
    await installUiFixture(page, { section: service });
    await installDensityData(page, { channels: 120 });
    await page.goto('/');
    const cards = page.locator(card);
    await expect(cards).toHaveCount(120);
    await expect(cards.first()).toBeVisible();
    await expect(cards.last()).toBeHidden();
    await page
      .locator('[data-card-grid] > [data-layout-key]')
      .last()
      .scrollIntoViewIfNeeded();
    await expect(cards.last()).toBeInViewport();
    await expect(cards.first()).toBeHidden();
  });

test('a resize lays the cards out once it settles and keeps the reader in place', async ({
  page,
}) => {
  await openLargeLibrary(page);
  await page
    .locator('[data-feed-scroll]')
    .evaluate((scroller) => (scroller.scrollTop = 1500));
  const before = await place(page);
  const zooms = await page.locator(grid).evaluate(async (node) => {
    const app = document.getElementById('app')!;
    const frame = () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
    const zooms: string[] = [];
    for (let step = 1; step <= 20; step++) {
      app.style.width = `${innerWidth - step * 10}px`;
      await frame();
      zooms.push(node.style.zoom);
    }
    return zooms;
  });
  // A slow runner can settle midway, but not at every step.
  expect(new Set(zooms).size).toBeLessThan(10);
  await settled(page);
  await expect
    .poll(() => page.locator(grid).evaluate((node) => node.style.zoom))
    .not.toBe(zooms[0]);
  const after = await place(page);
  expect(after.key).toBe(before.key);
  expect(after.hidden).toBeCloseTo(before.hidden, 1);
});

test('gaps and the smallest text keep their size while the window resizes', async ({
  page,
}) => {
  await openLargeLibrary(page);
  const steps = await page.locator(grid).evaluate(async (node) => {
    const app = document.getElementById('app')!;
    const text = node.querySelector<HTMLElement>('p')!;
    const [first, second] = node.children;
    const frame = () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
    const steps: { stretched: boolean; text: number; gap: number }[] = [];
    const widths = Array.from({ length: 20 }, (_, step) => step * 15);
    for (const less of [...widths, ...widths.toReversed()]) {
      app.style.width = `${innerWidth - less}px`;
      await frame();
      const shown = text.getBoundingClientRect().width / text.offsetWidth;
      steps.push({
        stretched: node.style.scale !== '',
        text: Number.parseFloat(getComputedStyle(text).fontSize) * shown,
        gap:
          second.getBoundingClientRect().left -
          first.getBoundingClientRect().right,
      });
    }
    return steps;
  });
  expect(steps.some(({ stretched }) => stretched)).toBe(true);
  for (const { text, gap } of steps) {
    expect(text).toBeGreaterThan(8.7);
    expect(text).toBeLessThan(9.4);
    expect(Math.abs(gap - 12)).toBeLessThan(0.5);
  }
});

test('the watchlist stays against its edge while the window resizes', async ({
  page,
}) => {
  await installUiFixture(page, { section: 'YouTube' });
  await installDensityData(page);
  await page.goto('/');
  await page
    .getByRole('button', { name: 'Open watchlists', exact: true })
    .click();
  const sidebar = page.locator('[data-youtube-watchlist-scale]');
  await expect(sidebar.locator('aside')).toBeVisible();
  await expect
    .poll(() => sidebar.evaluate((node) => node.getAnimations().length))
    .toBe(0);
  const steps = await sidebar.evaluate(async (node) => {
    const app = document.getElementById('app')!;
    const frame = () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
    const steps: { stretched: boolean; left: number; right: number }[] = [];
    for (let step = 1; step <= 20; step++) {
      app.style.width = `${innerWidth - step * 15}px`;
      await frame();
      const rect = node.getBoundingClientRect();
      const edge = node.parentElement!.getBoundingClientRect();
      steps.push({
        stretched: node.style.scale !== '',
        left: Math.abs(rect.left - edge.left),
        right: Math.abs(rect.right - edge.right),
      });
    }
    return steps;
  });
  expect(steps.some(({ stretched }) => stretched)).toBe(true);
  for (const { left, right } of steps) {
    expect(left).toBeLessThan(1);
    expect(right).toBeLessThan(1);
  }
});

test('a new density takes its final geometry before its cards are laid out again', async ({
  page,
}) => {
  await openLargeLibrary(page);
  for (const direction of [1, -1]) {
    const start = await page
      .locator(grid)
      .evaluate((node) => node.style.gridTemplateColumns);
    await page.locator(grid).dispatchEvent('wheel', {
      ctrlKey: true,
      deltaY: 120 * direction,
      bubbles: true,
      cancelable: true,
    });
    await expect
      .poll(() =>
        page.locator(grid).evaluate((node) => node.style.gridTemplateColumns),
      )
      .not.toBe(start);
    const early = await place(page);
    await settled(page);
    // Text at its minimum size only settles with the zoom.
    const { height } = await place(page);
    expect(Math.abs(height / early.height - 1)).toBeLessThan(0.01);
  }
});

test('the YouTube search field follows the sidebar without a layout on each frame', async ({
  page,
}) => {
  await installUiFixture(page, { section: 'YouTube' });
  await installDensityData(page);
  await page.goto('/');
  const input = page.getByRole('searchbox', { name: 'Search YouTube feed' });
  await expect(input).toBeVisible();
  await expect(page.locator('[data-page-content]')).toHaveAttribute(
    'data-page-phase',
    'idle',
  );
  const measure = () =>
    input.evaluate((node) => {
      const field = node.closest('form')!.getBoundingClientRect();
      const next = node
        .closest('form')!
        .nextElementSibling!.querySelector('button')!
        .getBoundingClientRect();
      const text = node.getBoundingClientRect();
      return {
        width: field.width,
        gap: next.left - field.right,
        inset: text.left - field.left,
        stretch: text.width / (node as HTMLElement).offsetWidth,
      };
    });
  const before = await measure();
  await pauseAnimations(page);
  await page
    .getByRole('button', { name: /^(Collapse|Expand) sidebar/ })
    .click();
  await expect
    .poll(() =>
      input.evaluate((node) => node.closest('form')!.getAnimations().length),
    )
    .toBeGreaterThan(0);
  expect(
    await input.evaluate((node) =>
      node
        .closest('form')!
        .getAnimations({ subtree: true })
        .flatMap((animation) =>
          (animation.effect as KeyframeEffect)
            .getKeyframes()
            .filter((frame) => 'width' in frame),
        ),
    ),
  ).toEqual([]);
  const widths: number[] = [];
  for (const progress of [0, 0.25, 0.5, 0.75]) {
    await seekAnimations(page, progress);
    const now = await measure();
    widths.push(now.width);
    expect(Math.abs(now.gap - before.gap)).toBeLessThan(1);
    expect(Math.abs(now.inset - before.inset)).toBeLessThan(1);
    expect(now.stretch).toBeCloseTo(1, 2);
  }
  expect(Math.abs(widths[0] - before.width)).toBeLessThan(1);
  expect(Math.abs(widths[3] - before.width)).toBeGreaterThan(20);
});

test('a layout change during a page entrance leaves the page usable', async ({
  page,
}) => {
  await installUiFixture(page, { section: 'YouTube' });
  await installDensityData(page);
  await page.goto('/');
  await page
    .getByRole('button', { name: 'Open watchlists', exact: true })
    .click();
  const content = page.locator('[data-page-content]');
  const navigation = page.getByRole('navigation', { name: 'Main navigation' });
  await navigation.getByRole('link', { name: 'Movies', exact: true }).click();
  await expect(page).toHaveURL(/#library\/movies/);
  await expect(content).toHaveAttribute('data-page-phase', 'idle');

  // The leaving copy plays on, in its own shadow tree.
  await page.evaluate(() => {
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (keyframes, options) {
      const animation = animate.call(this, keyframes, options);
      if (this.getRootNode() === document) animation.pause();
      return animation;
    };
  });
  await navigation.getByRole('link', { name: 'YouTube', exact: true }).click();
  await expect(content).toHaveAttribute('data-page-phase', 'entering');
  const feedAnimations = () =>
    page
      .locator('[data-feed-content]')
      .evaluate((feed) => feed.getAnimations().length);
  // Longer than any layout put off until after an animation.
  await page.waitForTimeout(700);
  expect(await feedAnimations()).toBe(1);

  await page.setViewportSize({ width: 1100, height: 700 });
  await expect.poll(feedAnimations).toBe(0);
  await expect(content).toHaveAttribute('data-page-phase', 'entering');
  await finishAnimations(page);
  await expect(content).toHaveAttribute('data-page-phase', 'idle');
  await expect(page.getByText('AbortError')).toHaveCount(0);
});
