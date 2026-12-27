import { expect, test } from '@playwright/test';
import { finishAnimations, seekAnimations } from './helpers/paused-animations';

const pages = [
  'discover',
  'library/movies',
  'library/movies/movie-0',
  'library/music',
  'online/youtube',
  'statistics',
  'settings/account',
  'settings/devices',
  'settings/analysis',
  'settings/retention',
  'settings/people',
  'settings/jobs',
  'settings/audit',
];

test.beforeEach(({ request }) => request.post('/__mock/reset'));

for (const path of pages)
  test(`${path} leaves from where it is when the sidebar resizes`, async ({
    page,
  }) => {
    await page.goto(`/#${path}`);
    await expect(page.locator('[data-page-content]')).toHaveAttribute(
      'data-page-phase',
      'idle',
    );
    await page.waitForLoadState('networkidle');
    await page.evaluate(async () => {
      const animate = Element.prototype.animate;
      await Promise.allSettled(
        document
          .getAnimations()
          .filter(
            (animation) =>
              animation.effect?.getComputedTiming().endTime !== Infinity,
          )
          .map((animation) => animation.finished),
      );
      const shown = (rect: DOMRect) =>
        rect.width > 0 &&
        rect.height > 0 &&
        rect.bottom > 0 &&
        rect.top < innerHeight;
      const before = [
        ...document.querySelectorAll<HTMLElement>(
          'main :is(h1, h2, h3, p, button, svg, img, input, select, td, th, strong)',
        ),
      ]
        .filter((element) => !element.closest('[data-card-grid]'))
        .map((element) => [element, element.getBoundingClientRect()] as const)
        .filter(([, rect]) => shown(rect));
      const animated: string[] = [];
      Element.prototype.animate = function (keyframes, options) {
        const animation = animate.call(this, keyframes, options);
        animation.pause();
        for (const frame of keyframes as Keyframe[])
          animated.push(...Object.keys(frame));
        return animation;
      };
      Object.assign(window, { before, animated, shown });
    });
    await page.getByRole('button', { name: 'Collapse sidebar' }).click();
    await expect(
      page.getByRole('button', { name: 'Expand sidebar' }),
    ).toBeVisible();
    await seekAnimations(page, 0);
    const { widths, moved } = await page.evaluate(() => {
      const { before, animated, shown } = window as unknown as {
        before: [HTMLElement, DOMRect][];
        animated: string[];
        shown: (rect: DOMRect) => boolean;
      };
      return {
        widths: animated.filter((property) => property === 'width').length,
        moved: before.flatMap(([element, from]) => {
          const to = element.getBoundingClientRect();
          return element.isConnected &&
            shown(to) &&
            Math.hypot(to.left - from.left, to.top - from.top) > 1.5
            ? [
                `${element.tagName} ${element.textContent?.trim().slice(0, 30)}: ${from.left},${from.top} to ${to.left},${to.top}`,
              ]
            : [];
        }),
      };
    });
    expect(widths).toBe(0);
    expect(moved).toEqual([]);
    await finishAnimations(page);
  });

test('the collapsed sidebar leaves the page beside it within reach', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 420 });
  await page.goto('/#library/movies');
  await page.getByRole('button', { name: 'Collapse sidebar' }).click();
  const navigation = page.getByRole('navigation', { name: 'Main navigation' });
  const movies = navigation.getByRole('link', { name: 'Movies', exact: true });
  await expect
    .poll(() => movies.evaluate((link) => link.getBoundingClientRect().width))
    .toBe(72);
  expect(
    await navigation.evaluate((node) => {
      const { top } = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(120, top + 20));
    }),
  ).toBe(false);
  await movies.hover();
  await page.mouse.wheel(0, 200);
  await expect
    .poll(() => navigation.evaluate((node) => node.scrollTop))
    .toBeGreaterThan(0);
});
