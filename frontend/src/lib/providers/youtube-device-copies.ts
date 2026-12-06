import type { CopySource } from '../device-copies/copies.svelte';
import type { YoutubeVideo } from './types';
import { youtubeThumbnailUrl } from './utils';

export const youtubeCopyId = (video: YoutubeVideo) =>
  `youtube:${video.videoId}`;

export function youtubeCopySource(video: YoutubeVideo): CopySource {
  return {
    id: youtubeCopyId(video),
    kind: 'youtube',
    title: video.title,
    detail: video.channelName,
    artwork: youtubeThumbnailUrl(video.thumbnailUrl) ?? undefined,
  };
}

/** The server can still give this video's file to a device copy. */
export function youtubeCopyAvailable(
  video: YoutubeVideo,
  downloadsEnabled: boolean,
  downloadReady = video.download?.status === 'ready',
) {
  return (
    (video.broadcastState === 'none' || video.broadcastState === 'replay') &&
    !video.isUpcoming &&
    (downloadReady ||
      (downloadsEnabled && video.availabilityStatus !== 'unavailable'))
  );
}
