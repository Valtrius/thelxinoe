// @vitest-environment svelte-environment
import { flushSync } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { navigationCache } from './navigation-cache';
import { pageData, type PageData, type PageRead } from './page-data.svelte';
import { pageList, type PageList } from './page-list.svelte';
import { publish } from './server-events.svelte';
import { invalidateSession } from './session';

let page: EventTarget & { hidden: boolean };
let close = () => {};
beforeEach(() => {
  vi.useFakeTimers();
  page = Object.assign(new EventTarget(), { hidden: false });
  vi.stubGlobal('document', page);
  vi.stubGlobal('window', new EventTarget());
});
afterEach(() => {
  close();
  close = () => {};
  navigationCache.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** Runs `create` as a component would while it initializes. */
function mount<T>(create: () => T): T {
  let created!: T;
  close = $effect.root(() => {
    created = create();
  });
  flushSync();
  return created;
}
const settled = async () => {
  await vi.advanceTimersByTimeAsync(0);
  flushSync();
};

/** A page whose reads the test answers one by one. */
function open(read: Partial<PageRead<string>> = {}) {
  const asked: {
    key: string;
    shown?: string;
    answer: (value: string) => Promise<void>;
    fail: (message: string) => Promise<void>;
  }[] = [];
  const data: PageData<string> = mount(() =>
    pageData<string>({
      ...read,
      load: (key, _signal, shown) =>
        new Promise((resolve, reject) =>
          asked.push({
            key,
            shown,
            answer: (value) => (resolve(value), settled()),
            fail: (message) => (reject(new Error(message)), settled()),
          }),
        ),
    }),
  );
  return { data, asked };
}
const changed = async (kind: string) => {
  publish({ id: 1, kind, payload: {} });
  flushSync();
  await settled();
};

it('shows only the answer to the newest key, whatever order they come in', async () => {
  let key = $state('a');
  const { data, asked } = open({ key: () => key });
  await asked[0].answer('first');
  key = 'b';
  await settled();
  expect(data.value).toBe('first');
  expect(data.current).toBeUndefined();
  key = 'c';
  await settled();
  expect(asked.map((read) => read.key)).toEqual(['a', 'b', 'c']);
  await asked[2].answer('third');
  await asked[1].answer('second');
  expect(data.current).toBe('third');
  expect(data.loading).toBe(false);
});

it('keeps the value a failed read could not renew, but not an earlier key’s', async () => {
  let key = $state('a');
  const { data, asked } = open({ key: () => key });
  await asked[0].answer('first');
  void data.refresh();
  await asked[1].fail('offline');
  expect(data.value).toBe('first');
  expect(data.error).toBe('offline');
  key = 'b';
  await settled();
  expect(data.error).toBe('');
  await asked[2].fail('missing');
  expect(data.value).toBeUndefined();
  expect(data.error).toBe('missing');
});

it('reads again once for the events that came during a read', async () => {
  const { data, asked } = open({ stale: 'settings' });
  await changed('jobs.changed');
  await changed('jobs.changed');
  expect(asked).toHaveLength(1);
  await asked[0].answer('old');
  expect(data.value).toBe('old');
  expect(asked).toHaveLength(2);
  await asked[1].answer('new');
  await changed('youtube.changed');
  expect(data.value).toBe('new');
  expect(asked).toHaveLength(2);
});

it('drops a read that started before a change the page made', async () => {
  const { data, asked } = open();
  const refreshed = data.refresh();
  await settled();
  expect(asked).toHaveLength(2);
  await asked[1].answer('after');
  await refreshed;
  await asked[0].answer('before');
  expect(data.value).toBe('after');
});

it('drops an answer that belongs to a session that ended', async () => {
  const { data, asked } = open();
  invalidateSession();
  await asked[0].answer('private');
  expect(data.value).toBeUndefined();
});

it('reads on its interval, and waits for a hidden page to return', async () => {
  const { asked } = open({ every: 1000 });
  await asked[0].answer('one');
  await vi.advanceTimersByTimeAsync(1000);
  expect(asked).toHaveLength(2);
  await asked[1].answer('two');
  page.hidden = true;
  page.dispatchEvent(new Event('visibilitychange'));
  await vi.advanceTimersByTimeAsync(5000);
  expect(asked).toHaveLength(2);
  page.hidden = false;
  page.dispatchEvent(new Event('visibilitychange'));
  await settled();
  expect(asked).toHaveLength(3);
});

it('reads nothing without a key, and lets go of the value', async () => {
  let key = $state<string | null>(null);
  const { data, asked } = open({ key: () => key, stale: 'settings' });
  expect(data.loading).toBe(false);
  await changed('jobs.changed');
  expect(asked).toHaveLength(0);
  key = 'a';
  await settled();
  await asked[0].answer('first');
  key = null;
  await settled();
  expect(data.value).toBeUndefined();
});

it('shows the last visit at once, and what the page changed in it', async () => {
  const visit = () => open({ key: () => 'list', cache: 'catalog' });
  const first = visit();
  await first.asked[0].answer('read');
  first.data.set('changed here');
  close();
  const second = visit();
  await settled();
  expect(second.data.value).toBe('changed here');
  expect(second.asked).toHaveLength(0);
  void second.data.refresh();
  await settled();
  expect(second.asked).toHaveLength(1);
});

type Row = { id: string };
function openList(key: () => string) {
  const asked: {
    limit: number;
    offset: number;
    answer: (ids: string[], total: number) => Promise<void>;
    fail: () => Promise<void>;
  }[] = [];
  const list: PageList<Row> = mount(() =>
    pageList<Row>({
      key,
      size: 2,
      stale: 'catalog',
      id: (row) => row.id,
      part: (_key, limit, offset) =>
        new Promise((resolve, reject) =>
          asked.push({
            limit,
            offset,
            answer: (ids, total) => (
              resolve({ items: ids.map((id) => ({ id })), total }),
              settled()
            ),
            fail: () => (reject(new Error('offline')), settled()),
          }),
        ),
    }),
  );
  return { list, asked, ids: () => list.items.map((row) => row.id).join('') };
}

it('adds the next part once, and keeps every part when read again', async () => {
  const { list, asked, ids } = openList(() => 'all');
  await asked[0].answer(['a', 'b'], 4);
  void list.more();
  void list.more();
  expect(asked).toHaveLength(2);
  expect(asked[1]).toMatchObject({ limit: 2, offset: 2 });
  await asked[1].answer(['b', 'c'], 4);
  expect(ids()).toBe('abc');
  void list.refresh();
  await settled();
  expect(asked[2]).toMatchObject({ limit: 3, offset: 0 });
});

it('goes on after another list replaced the one it was adding to', async () => {
  let key = $state('all');
  const { list, asked, ids } = openList(() => key);
  await asked[0].answer(['a', 'b'], 4);
  void list.more();
  key = 'search';
  await settled();
  await asked[2].answer(['x', 'y'], 4);
  expect(list.extendable).toBe(true);
  void list.more();
  await asked[1].answer(['c', 'd'], 4);
  expect(ids()).toBe('xy');
  await asked[3].answer(['z'], 3);
  expect(ids()).toBe('xyz');
  expect(list.extendable).toBe(false);
});

it('waits for the reader to retry a part that failed', async () => {
  const { list, asked, ids } = openList(() => 'all');
  await asked[0].answer(['a', 'b'], 3);
  void list.more();
  await asked[1].fail();
  expect(list.extendError).toBe('offline');
  expect(list.extendable).toBe(false);
  void list.retry();
  await asked[2].answer(['c'], 3);
  expect(ids()).toBe('abc');
});
