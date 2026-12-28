import { navigationCache } from '../navigation-cache';
import { api, preferences } from './api';
import type {
  TwitchLiveStream,
  YoutubeFeedQuery,
  YoutubeVideoPage,
} from './types';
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

export const readTwitchFeed = (
  accept: Accept<TwitchLiveStream[]>,
  freshFor?: number,
) =>
  navigationCache.read(
    'twitch',
    'feed',
    () => api.twitchStreams(),
    accept,
    freshFor,
  );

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
