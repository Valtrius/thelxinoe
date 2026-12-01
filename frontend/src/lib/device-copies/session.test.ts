import { beforeEach, expect, it, vi } from 'vitest';
import type { PlayedSpan } from './journal';
import type { DeviceCopy } from './store';

const api = vi.fn();
const spans = new Map<string, PlayedSpan>();
vi.mock('../api', () => ({
  api: (...args: unknown[]) => api(...args),
  ApiError: class extends Error {},
}));
vi.mock('../playback', () => ({ capabilities: () => ({}) }));
vi.mock('./copies.svelte', () => ({ deviceCopies: { watched: vi.fn() } }));
vi.mock('./store', () => ({
  copyFile: async () => new Blob(),
  readExtra: async () => new Blob(['WEBVTT']),
}));
vi.mock('./journal', () => ({
  recordSpan: (span: PlayedSpan) => spans.set(span.id, { ...span }),
  dropSpan: (id: string) => spans.delete(id),
  rememberPosition: () => {},
  localPosition: () => undefined,
  syncPlayback: async () => {},
}));
const { copySessions } = await import('./session');

const copy: DeviceCopy = {
  media_id: 'movie-1',
  kind: 'movie',
  title: 'Movie',
  saved_at: 0,
  state: 'complete',
  received: 100,
  file_id: 'file-1',
  generation: 'g',
  size: 100,
  duration: 100,
  subtitles: [
    { id: 'en', language: 'en', title: '', forced: false },
    { id: 'fr-forced', language: 'fr', title: '', forced: true },
  ],
  forced_subtitle: 'fr-forced',
};
const preferences = {
  quality: 'auto',
  audio_language: '',
  subtitle_language: 'en',
  subtitles: false,
  replay_gain: 'off',
  subtitle_size: 1,
  autoplay: true,
} as const;
const report = (
  state: 'playing' | 'paused' | 'stopped',
  active_seconds: number,
) => ({ sequence: 0, position: 100, state, active_seconds });

beforeEach(() => {
  api.mockReset();
  spans.clear();
  vi.stubGlobal('URL', {
    createObjectURL: () => 'blob:x',
    revokeObjectURL: () => {},
  });
});

it('shows the forced subtitle with subtitles off, and the chosen one with them on', async () => {
  api.mockRejectedValue(new TypeError('offline'));
  const off = await copySessions(copy, preferences).prepare({
    choice: { id: copy.media_id, kind: 'movie', title: '' },
  } as never);
  expect(off.selected_subtitle).toBe('fr-forced');
  const on = await copySessions(copy, {
    ...preferences,
    subtitles: true,
  }).prepare({
    choice: { id: copy.media_id, kind: 'movie', title: '' },
  } as never);
  expect(on.selected_subtitle).toBe('en');
});

it('keeps nothing when the player reports an end the server already took', async () => {
  const sessions = copySessions(copy, preferences);
  api.mockResolvedValueOnce({ id: 'p', position: 0 });
  await sessions.prepare({
    choice: { id: copy.media_id, kind: 'movie', title: '' },
  } as never);
  api.mockResolvedValueOnce({ accepted: true });
  await sessions.progress('p', report('stopped', 90));
  api.mockResolvedValueOnce({ accepted: false });
  await sessions.progress('p', report('stopped', 90));
  expect([...spans.values()]).toEqual([]);
});

it('ends a kept span when playback last moved, not when a paused player closes', async () => {
  vi.useFakeTimers({ now: 0 });
  try {
    api.mockRejectedValue(new TypeError('offline'));
    const sessions = copySessions(copy, preferences);
    await sessions.prepare({
      choice: { id: copy.media_id, kind: 'movie', title: '' },
    } as never);
    vi.setSystemTime(600_000);
    await sessions.progress('p', report('paused', 600));
    vi.setSystemTime(36_000_000);
    await sessions.progress('p', report('stopped', 600));
    expect([...spans.values()]).toMatchObject([
      { started_at: 0, ended_at: 600_000, active_seconds: 600, open: false },
    ]);
  } finally {
    vi.useRealTimers();
  }
});
