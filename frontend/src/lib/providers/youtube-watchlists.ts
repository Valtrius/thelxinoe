import type { YoutubeWatchlist } from './types';

export function sortedYoutubeWatchlistItems(watchlist: YoutubeWatchlist) {
  const items = [...watchlist.items];
  if (watchlist.sortMode === 'manual') return items;
  return items.sort((left, right) => {
    if (left.metadataPending || right.metadataPending) {
      return (
        Number(Boolean(left.metadataPending)) -
          Number(Boolean(right.metadataPending)) ||
        left.manualPosition - right.manualPosition
      );
    }
    const delta =
      Date.parse(left.video.publishedAt) - Date.parse(right.video.publishedAt);
    return watchlist.sortDirection === 'asc' ? delta : -delta;
  });
}

export class KeyedAsyncQueue {
  private tails = new Map<string, Promise<void>>();

  run<T>(key: string | string[], operation: () => Promise<T>): Promise<T> {
    const keys = typeof key === 'string' ? [key] : key;
    const result = Promise.all(keys.map((id) => this.tails.get(id))).then(
      operation,
    );
    const tail = result.then(
      () => undefined,
      () => undefined,
    );
    for (const id of keys) this.tails.set(id, tail);
    void tail.then(() => {
      for (const id of keys)
        if (this.tails.get(id) === tail) this.tails.delete(id);
    });
    return result;
  }
}
