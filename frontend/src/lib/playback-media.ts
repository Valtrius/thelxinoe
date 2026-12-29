import { api } from './api';
import { deviceCopies } from './device-copies/copies.svelte';
import {
  copyInfo,
  copyPreferences,
  copySessions,
} from './device-copies/session';
import {
  playbackRequest,
  type MediaChoice,
  type MediaInfo,
  type Preparation,
} from './playback';
import type { SessionApi } from './playback-session';

export type LoadedMedia = {
  info: MediaInfo;
  /** Where its sessions play, when not on the server. */
  sessions?: SessionApi;
};

/** What `choice` plays from: its copy on this device, or else the server. */
export async function loadMedia(
  choice: MediaChoice,
  preparation: Preparation,
): Promise<LoadedMedia> {
  const saved = deviceCopies.playable(choice.id);
  // A copy holds one edition; another one chosen plays from the server.
  if (saved && (!choice.fileId || choice.fileId === saved.file_id)) {
    const preferences = await copyPreferences();
    return {
      info: copyInfo(saved, preferences),
      sessions: copySessions(saved, preferences),
    };
  }
  if (choice.resolveYoutube)
    await playbackRequest(
      () =>
        api('/online/youtube/resolve', 'POST', {
          video_id: choice.id.slice('youtube:'.length),
        }),
      preparation,
    );
  return {
    info: await playbackRequest(
      () => api<MediaInfo>(`/catalog/${choice.id}/playback`),
      preparation,
    ),
  };
}
