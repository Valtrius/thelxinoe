import { navigationCache } from '../navigation-cache';
import { firstScreenCards } from '../card-mounting.svelte';
import { api, preferences, type TwitchFeed } from './api';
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
/** Reading the feed again keeps the streams it shows. */
export const readTwitchFeed = (
  accept: Accept<TwitchFeed>,
  shown = 0,
  freshFor?: number,
) =>
  navigationCache.read(
    'twitch',
    'feed',
    () => api.twitchStreams(Math.max(twitchPageSize, shown)),
    accept,
    freshFor,
  );
export const keepTwitchFeed = (feed: TwitchFeed) =>
  navigationCache.update('twitch', 'feed', feed);

/**
 * Requests a feed as its page opens. Its view mounts once the account arrives,
 * and then joins this read or finds its result.
 */
export function startFeed(provider: 'youtube' | 'twitch') {
  const read =
    provider === 'twitch'
      ? readTwitchFeed(() => {})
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
