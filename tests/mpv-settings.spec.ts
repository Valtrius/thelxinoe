import { expect, test, type Page } from '@playwright/test';
import { installMpvBackend } from './helpers/mpv-backend';

test.use({
  userAgent:
    'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15',
});

const config = `# Picture
profile=high-quality
video-sync=audio
sub-color='#FCCE00' #subtitles
sub-pos=95
`;

const calls = (page: Page, command: string) =>
  page.evaluate(
    (command) =>
      (
        window as unknown as {
          mpvCalls: { command: string; args: Record<string, unknown> }[];
        }
      ).mpvCalls
        .filter((call) => call.command === command)
        .map((call) => call.args),
    command,
  );
const file = (page: Page, name: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as { mpvFiles: Record<string, string> }).mpvFiles[
        name
      ],
    name,
  );
const card = (page: Page, title: string) =>
  page
    .locator('.settings-card')
    .filter({ has: page.getByRole('heading', { name: title, exact: true }) });

test('installs MPV with the configuration already on the computer', async ({
  page,
}, testInfo) => {
  const fixture = await installMpvBackend(page, { detected: false, config });
  await page.goto('/');
  await expect(
    page.getByRole('radio', { name: /Managed by Thelxinoe/ }),
  ).toBeChecked();
  await expect(page.getByRole('radio', { name: /Import mine/ })).toBeChecked();
  await expect(page.getByText('/home/viewer/.config/mpv')).toBeVisible();
  const player = card(page, 'Player');
  const before = await player.boundingBox();
  await page.getByRole('button', { name: 'Install MPV' }).click();
  await expect(page.getByText('31 / 62 MB')).toBeVisible();
  expect(await player.boundingBox()).toEqual(before);
  await page.screenshot({ path: testInfo.outputPath('installing.png') });
  await page.evaluate(() =>
    (window as unknown as { finishInstall: () => void }).finishInstall(),
  );
  await expect(page.getByText('MPV 0.42.0')).toBeVisible();
  await expect(page.getByText('mpvSockets.lua')).toBeVisible();
  await expect(page.getByLabel('Quality', { exact: true })).toHaveValue(
    'high-quality',
  );
  expect((await player.boundingBox())!.y).toBe(before!.y);
  expect(await calls(page, 'mpv_setup')).toEqual([
    { configuration: 'import', directory: '/home/viewer/.config/mpv' },
  ]);

  await page.getByRole('radio', { name: /My own MPV/ }).check();
  await expect(card(page, 'Plugins')).toHaveCount(0);
  await page.getByRole('radio', { name: /Managed by Thelxinoe/ }).check();
  await expect(card(page, 'Plugins')).toBeVisible();
  expect(await calls(page, 'mpv_setup')).toHaveLength(1);
  expect(fixture.errors).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

test('saves each setting at once without moving the others', async ({
  page,
}) => {
  const fixture = await installMpvBackend(page, { installed: true, config });
  await page.goto('/');
  await expect(page.getByText('Window border')).toBeVisible();
  // Where every row starts, whatever the page scrolls to.
  const rows = () =>
    card(page, 'Settings')
      .locator('.setting-row')
      .evaluateAll((rows) => rows.map((row) => (row as HTMLElement).offsetTop));
  const before = await rows();

  await page.getByRole('switch', { name: 'Smooth motion' }).check();
  await expect
    .poll(() => file(page, 'mpv.conf'))
    .toContain('video-sync=display-resample\n');
  await page.getByLabel('Color', { exact: true }).fill('#00ff00');
  await expect
    .poll(() => file(page, 'mpv.conf'))
    .toContain('sub-color="#00ff00" #subtitles\n');
  await page
    .getByRole('slider', { name: 'Distance from the bottom' })
    .fill('10');
  await expect.poll(() => file(page, 'mpv.conf')).toContain('sub-pos=90\n');
  await page
    .getByRole('button', { name: "Back to MPV's default for Quality" })
    .click();
  await expect.poll(() => file(page, 'mpv.conf')).not.toContain('profile');
  await expect(page.getByText('Saved', { exact: true })).toBeVisible();
  expect(await rows()).toEqual(before);

  const search = page.getByRole('searchbox', {
    name: 'Search all MPV options',
  });
  await search.fill('tone');
  await page.getByLabel('tone-mapping', { exact: true }).selectOption('spline');
  await expect
    .poll(() => file(page, 'mpv.conf'))
    .toContain('tone-mapping=spline\n');
  await search.fill('nothing like this');
  await expect(page.getByText('No option matches.')).toBeVisible();
  expect(fixture.errors).toEqual([]);
});

test('turns plugins and scripts on and off, and deletes them', async ({
  page,
}) => {
  const fixture = await installMpvBackend(page, { installed: true, config });
  await page.goto('/');
  const plugins = card(page, 'Plugins');
  await plugins.getByRole('switch', { name: 'mpvSockets.lua' }).uncheck();
  await expect
    .poll(() => calls(page, 'mpv_script_enable'))
    .toEqual([{ name: 'mpvSockets.lua', enabled: false }]);
  await plugins.getByRole('switch', { name: 'sub-select' }).check();
  await expect(
    plugins.getByText('Picks subtitles by language · 2025-04-04'),
  ).toBeVisible();

  await expect(plugins.getByText(/your copy/)).toBeVisible();
  await plugins
    .getByRole('button', { name: 'More actions for thumbfast' })
    .click();
  await page
    .getByRole('menuitem', { name: 'Use the official version' })
    .click();
  await expect(
    plugins.getByText('Thumbnails on the timeline · 2026-12-13'),
  ).toBeVisible();

  await plugins
    .getByRole('button', { name: 'More actions for kwin-ontop.lua' })
    .click();
  await page.getByRole('menuitem', { name: 'Delete…' }).click();
  await page
    .getByRole('dialog', { name: 'Delete kwin-ontop.lua?' })
    .getByRole('button', { name: 'Delete', exact: true })
    .click();
  await expect(plugins.getByText('kwin-ontop.lua')).toHaveCount(0);

  await plugins.getByRole('button', { name: 'Open folder' }).click();
  await expect
    .poll(() => calls(page, 'mpv_open_configuration_directory'))
    .toEqual([{ scripts: true }]);
  await page.evaluate(() => {
    (window as unknown as { mpvPicked: string }).mpvPicked = '/tmp/mine.lua';
  });
  await plugins.getByRole('button', { name: 'Add a script…' }).click();
  await expect(plugins.getByRole('switch', { name: 'mine.lua' })).toBeChecked();
  expect(fixture.errors).toEqual([]);
});

test('edits the files and undoes an import', async ({ page }) => {
  const fixture = await installMpvBackend(page, { installed: true, config });
  await page.goto('/');
  const settings = card(page, 'Settings');
  await page.getByRole('button', { name: 'More actions for uosc' }).click();
  await page.getByRole('menuitem', { name: 'Edit uosc.conf' }).click();
  await expect(
    settings.getByRole('textbox', { name: 'uosc.conf' }),
  ).toHaveValue('timeline_style=line\n');

  await settings.getByRole('button', { name: 'mpv.conf' }).click();
  const editor = settings.getByRole('textbox', { name: 'mpv.conf' });
  await expect(editor).toHaveValue(config);
  await editor.fill('volume=40\ntypo=1\n');
  await settings.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(settings.getByRole('alert')).toHaveText(
    'Line 2: typo (option not found)',
  );
  await settings.getByRole('button', { name: 'input.conf' }).click();
  await settings.getByRole('button', { name: 'mpv.conf' }).click();
  await expect(editor).toHaveValue('volume=40\ntypo=1\n');

  await page.evaluate(() => {
    (window as unknown as { mpvFiles: Record<string, string> }).mpvFiles[
      'mpv.conf'
    ] = 'volume=10\n';
  });
  await editor.fill('volume=40\n');
  await settings.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(settings.getByRole('alert')).toContainText('has changed');
  await settings.getByRole('button', { name: 'Save my version' }).click();
  await expect.poll(() => file(page, 'mpv.conf')).toBe('volume=40\n');
  await settings.getByRole('button', { name: 'Back to settings' }).click();
  await expect(
    settings.getByRole('slider', { name: 'Starting volume' }),
  ).toHaveValue('40');

  await settings.getByRole('button', { name: 'Import…' }).click();
  await page
    .getByRole('dialog', { name: 'Replace this configuration?' })
    .getByRole('button', { name: 'Import', exact: true })
    .click();
  await expect(
    settings.getByRole('slider', { name: 'Starting volume' }),
  ).toHaveValue('100');
  await settings.getByRole('button', { name: 'Undo import' }).click();
  await expect(
    settings.getByRole('slider', { name: 'Starting volume' }),
  ).toHaveValue('40');
  await expect(
    settings.getByRole('button', { name: 'Undo import' }),
  ).toHaveCount(0);
  expect(fixture.errors).toEqual([]);
});
