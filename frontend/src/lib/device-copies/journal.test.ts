import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import {
  localPosition,
  pendingSpans,
  recordSpan,
  rememberPosition,
  syncPlayback,
  type PlayedSpan,
} from './journal';

function storage() {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    removeItem: (key: string) => void values.delete(key),
  };
}
const span = (id: string, extra: Partial<PlayedSpan> = {}): PlayedSpan => ({
  id,
  media_id: 'movie-1',
  file_id: 'file-1',
  generation: 'g',
  edition: '',
  duration: 100,
  started_at: 1_000,
  ended_at: 2_000,
  position: 30,
  active_seconds: 20,
  open: false,
  ...extra,
});
const answer = (status: number) => ({
  ok: status < 400,
  status,
  json: async () =>
    status < 400 ? {} : { error: { code: 'refused', message: 'Refused' } },
});

beforeEach(() => vi.stubGlobal('localStorage', storage()));
afterEach(() => vi.unstubAllGlobals());

it('a span still playing waits until its player stops or leaves it', () => {
  recordSpan(span('a', { open: true, ended_at: 10_000 }));
  expect(pendingSpans(10_000)).toEqual([]);
  // Updated in place, it ends once stopped.
  recordSpan(span('a', { open: false, ended_at: 12_000, position: 50 }));
  expect(pendingSpans(12_000)).toMatchObject([{ id: 'a', position: 50 }]);
  // A tab closed mid-play leaves its span open; it counts as ended later.
  recordSpan(span('b', { open: true, ended_at: 10_000 }));
  expect(pendingSpans(10_000 + 119_000).map(({ id }) => id)).toEqual(['a']);
  expect(pendingSpans(10_000 + 120_000).map(({ id }) => id)).toEqual([
    'a',
    'b',
  ]);
});

it('remembers where each copy was left', () => {
  rememberPosition('movie-1', 30);
  rememberPosition('movie-2', 60);
  rememberPosition('movie-1', 45);
  expect(localPosition('movie-1')).toBe(45);
  expect(localPosition('movie-2')).toBe(60);
  expect(localPosition('movie-3')).toBeUndefined();
});

it('sends spans one at a time and keeps those the server did not receive', async () => {
  recordSpan(span('taken'));
  recordSpan(span('unreadable'));
  recordSpan(span('kept'));
  const sent: string[] = [];
  const fetch = vi.fn(async (_url: string, { body }: RequestInit) => {
    const [{ id, open }] = JSON.parse(String(body)).items;
    expect(open).toBeUndefined();
    sent.push(id);
    if (id === 'unreadable') return answer(400);
    if (id === 'kept') throw new TypeError('Failed to fetch');
    return answer(200);
  });
  vi.stubGlobal('fetch', fetch);
  await syncPlayback();
  expect(sent).toEqual(['taken', 'unreadable', 'kept']);
  expect(pendingSpans().map(({ id }) => id)).toEqual(['kept']);
  // A server error also waits for the next attempt.
  fetch.mockImplementation(async () => answer(503));
  await syncPlayback();
  expect(pendingSpans().map(({ id }) => id)).toEqual(['kept']);
  fetch.mockImplementation(async () => answer(200));
  await syncPlayback();
  expect(pendingSpans()).toEqual([]);
});

it('syncs again after a sync that found nothing to send', async () => {
  const fetch = vi.fn(async () => answer(200));
  vi.stubGlobal('fetch', fetch);
  await syncPlayback();
  recordSpan(span('later'));
  await syncPlayback();
  expect(fetch).toHaveBeenCalledTimes(1);
  expect(pendingSpans()).toEqual([]);
});
