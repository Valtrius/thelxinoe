import { navigationCache } from '../navigation-cache';
import { firstScreenCards } from '../card-mounting.svelte';
import { api, preferences } from './api';
import type { YoutubeFeedQuery, YoutubeVideoPage } from './types';
import {
  parseYoutubeFeedPreferences,
  youtubeFeedPreferencesKey,
  youtubeFeedQuery,
} from './youtube-feed-preferences';

type Accept<T> = (value: T) => void | Promise<void>;

export const readYoutubeFeed = (
  query: YoutubeFeedQuery,
  accept: Accept<YoutubeVideoPage>,
) =>
  navigationCache.read(
    'youtube',
    `feed:${JSON.stringify(query)}`,
    () => api.youtubeVideos(query, 0),
    accept,
  );

export const twitchPageSize = firstScreenCards;
export const twitchFeedKey = 'feed';
export async function twitchPart(limit: number, offset = 0) {
  const { streams, total } = await api.twitchStreams(limit, offset);
  return { items: streams, total };
}
/**
 * Requests a feed as its page opens. Its view mounts once the account arrives,
 * and then joins this read or finds its result.
 */
export function startFeed(provider: 'youtube' | 'twitch') {
  const read =
    provider === 'twitch'
      ? navigationCache.read(
          'twitch',
          twitchFeedKey,
          () => twitchPart(twitchPageSize),
          () => {},
        )
      : readYoutubeFeed(
          youtubeFeedQuery(
            parseYoutubeFeedPreferences(
              preferences.getItem(youtubeFeedPreferencesKey),
            ),
          ),
          () => {},
        );
  // The view's own read reports a failure.
  void read.catch(() => {});
}
