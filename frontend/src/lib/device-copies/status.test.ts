import { expect, it } from 'vitest';
import { copyProgress, copyStatus, transferStatus } from './status';
import type { DeviceCopy } from './store';

const copy = (extra: Partial<DeviceCopy>): DeviceCopy => ({
  media_id: 'movie-1',
  kind: 'movie',
  title: 'Movie',
  saved_at: 0,
  state: 'queued',
  received: 0,
  ...extra,
});

it('describes each state of a copy, and why it is held', () => {
  const downloading = copy({
    state: 'downloading',
    size: 4 * 1024 ** 3,
    received: 1024 ** 3,
  });
  expect(copyProgress(downloading)).toBe(25);
  expect(copyStatus(downloading)).toBe('Downloading 25% · 1 GB of 4 GB');
  expect(copyStatus(downloading, 'Waiting for Wi-Fi')).toBe(
    'Downloading 25% · 1 GB of 4 GB · Waiting for Wi-Fi',
  );
  expect(copyStatus({ ...downloading, paused: true })).toBe(
    'Paused 25% · 1 GB of 4 GB',
  );
  expect(transferStatus(downloading, undefined, 4.5 * 1024 ** 2)).toBe(
    '25% · 1 GB of 4 GB · 4.5 MB/s',
  );
  expect(transferStatus(downloading, 'Waiting for Wi-Fi', 1)).toBe(
    '25% · 1 GB of 4 GB · Waiting for Wi-Fi',
  );
  expect(
    transferStatus(
      { ...downloading, paused: true },
      undefined,
      4.5 * 1024 ** 2,
    ),
  ).toBe('Paused · 25% · 1 GB of 4 GB');
  expect(transferStatus(copy({ state: 'queued' }))).toBe('Queued');
  expect(copyStatus(copy({ state: 'queued', paused: true }))).toBe('Paused');
  expect(copyStatus(copy({ state: 'queued' }))).toBe('Queued');
  expect(copyStatus(copy({ state: 'queued' }), 'Waiting for the server')).toBe(
    'Waiting for the server',
  );
  expect(copyStatus(copy({ state: 'waiting' }))).toBe(
    'Waiting for the server to download it',
  );
  expect(copyStatus(copy({ state: 'complete', size: 1024 ** 2 }))).toBe('1 MB');
  expect(copyStatus(copy({ state: 'failed', error: 'Gone' }))).toBe('Gone');
  expect(copyProgress(copy({ state: 'complete', size: 10 }))).toBeNull();
});
