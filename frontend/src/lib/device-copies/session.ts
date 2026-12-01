import { api, ApiError } from '../api';
import {
  capabilities,
  type MediaInfo,
  type Playback,
  type Preferences,
} from '../playback';
import type { ProgressReport, SessionApi } from '../playback-session';
import { copyFile, readExtra, type DeviceCopy } from './store';
import {
  dropSpan,
  localPosition,
  recordSpan,
  rememberPosition,
  syncPlayback,
  type PlayedSpan,
} from './journal';
import { deviceCopies } from './copies.svelte';

/** How long playback of a copy waits for the server before it plays without it. */
const serverWait = 4000;
const preferencesKey = 'thelxinoe:device-copies:preferences';
const defaults: Preferences = {
  quality: 'auto',
  audio_language: '',
  subtitle_language: '',
  subtitles: false,
  replay_gain: 'off',
  subtitle_size: 1,
  autoplay: true,
};
/** Played to here, a video is finished, as the server counts it. */
const finished = (position: number, duration: number) =>
  position >= duration * 0.9;

/** The viewer's playback preferences, or the last ones this browser read. */
export async function copyPreferences(): Promise<Preferences> {
  try {
    const value = await api<Preferences>(
      '/playback/preferences',
      'GET',
      undefined,
      AbortSignal.timeout(serverWait),
    );
    try {
      localStorage.setItem(preferencesKey, JSON.stringify(value));
    } catch {
      // The next offline playback uses the defaults.
    }
    return value;
  } catch {
    try {
      return {
        ...defaults,
        ...JSON.parse(localStorage.getItem(preferencesKey) ?? '{}'),
      };
    } catch {
      return defaults;
    }
  }
}

export function copyInfo(
  copy: DeviceCopy,
  preferences: Preferences,
): MediaInfo {
  return {
    sources: [
      {
        id: copy.file_id!,
        edition: copy.edition ?? '',
        duration: copy.duration!,
        video: copy.video ?? true,
        tracks: [],
        probe: {},
        size: copy.size!,
      },
    ],
    preferences,
    progress: [],
    watched: false,
  };
}

// The object URLs of the copy that played last, released when the next one starts.
let objectUrls: string[] = [];

/**
 * The session endpoints of `copy`, which plays from this device. While the server answers
 * it reports there like any playback; the playback it can't report is kept for later.
 */
export function copySessions(
  copy: DeviceCopy,
  preferences: Preferences,
): SessionApi {
  const fields = {
    media_id: copy.media_id,
    file_id: copy.file_id!,
    generation: copy.generation!,
    edition: copy.edition ?? '',
    duration: copy.duration!,
  };
  let online = false;
  // What the server has not recorded: since it last took a report.
  let span: PlayedSpan | undefined;
  let recordedAt = Date.now();
  let recordedSeconds = 0;
  // The server took the report that ended this playback.
  let ended = false;
  function keep(report: ProgressReport) {
    const active = Math.max(0, (report.active_seconds ?? 0) - recordedSeconds);
    span = {
      id: span?.id ?? crypto.randomUUID(),
      ...fields,
      started_at: span?.started_at ?? recordedAt,
      // A pause doesn't stretch the span over time nobody watched.
      ended_at:
        span && active <= span.active_seconds ? span.ended_at : Date.now(),
      position: report.position,
      active_seconds: active,
      open: report.state !== 'stopped',
    };
    recordSpan(span);
    if (!span.open) void syncPlayback();
  }
  // A server that no longer knows the session hears nothing more from it.
  function lost(error: unknown) {
    if (error instanceof ApiError && error.status === 401) throw error;
    if (!(error instanceof ApiError) || error.status >= 500) return;
    online = false;
  }
  return {
    async prepare({ choice, at }): Promise<Playback> {
      for (const url of objectUrls) URL.revokeObjectURL(url);
      objectUrls = [URL.createObjectURL(await copyFile(copy.media_id))];
      const subtitles: Playback['subtitles'] = [];
      for (const subtitle of copy.subtitles ?? []) {
        const file = await readExtra(
          copy.media_id,
          `subtitle-${encodeURIComponent(subtitle.id)}.vtt`,
        );
        if (!file) continue;
        const url = URL.createObjectURL(file);
        objectUrls.push(url);
        subtitles.push({ ...subtitle, codec: 'webvtt', url });
      }
      let id: string;
      let position = at ?? choice.position;
      try {
        const started = await api<{ id: string; position: number }>(
          '/device-copies/playback',
          'POST',
          { ...fields, position },
          AbortSignal.timeout(serverWait),
        );
        id = started.id;
        position = started.position;
        online = true;
      } catch (error) {
        if (error instanceof ApiError && error.status === 401) throw error;
        id = `device-${crypto.randomUUID()}`;
        position ??= localPosition(copy.media_id) ?? 0;
        if (finished(position, fields.duration)) position = 0;
      }
      recordedAt = Date.now();
      const selected =
        (preferences.subtitles
          ? subtitles.find(
              (subtitle) => subtitle.language === preferences.subtitle_language,
            )
          : undefined
        )?.id ??
        subtitles.find((subtitle) => subtitle.id === copy.forced_subtitle)
          ?.id ??
        null;
      return {
        id,
        local: true,
        url: objectUrls[0],
        mode: 'direct',
        file_id: copy.file_id,
        generation: copy.generation,
        position,
        duration: fields.duration,
        timeline_start: 0,
        video: copy.video ?? true,
        tracks: [],
        subtitles,
        selected_subtitle: selected,
        options: {
          quality: 'original',
          audio: null,
          subtitle: selected,
          capabilities: capabilities(),
        },
        chapters: copy.chapters ?? [],
        probe: {},
        replay_gain: 'off',
      };
    },
    async progress(id, report, signal) {
      rememberPosition(copy.media_id, report.position);
      if (
        report.state === 'stopped' &&
        finished(report.position, fields.duration)
      )
        // The player lets go of the file first.
        setTimeout(() => void deviceCopies.watched(copy.media_id), 1000);
      if (online)
        try {
          const { accepted } = await api<{ accepted: boolean }>(
            `/playback/${id}/progress`,
            'POST',
            report,
            signal,
          );
          if (accepted) {
            recordedAt = Date.now();
            recordedSeconds = report.active_seconds ?? recordedSeconds;
            ended = report.state === 'stopped';
            if (span) dropSpan(span.id);
            span = undefined;
            return;
          }
          // Closing the player after its end reports the end again.
          if (
            ended &&
            report.state === 'stopped' &&
            (report.active_seconds ?? 0) <= recordedSeconds
          )
            return;
          // The server stopped the session, as it does one that went quiet.
          online = false;
        } catch (error) {
          lost(error);
        }
      keep(report);
    },
    async seek() {
      throw new Error('A device copy seeks in place');
    },
    async keepalive(id) {
      if (!online) return;
      try {
        await api(`/playback/${id}/keepalive`, 'POST');
      } catch (error) {
        lost(error);
      }
    },
    async end(id) {
      if (span) dropSpan(span.id);
      if (online) await api(`/playback/${id}`, 'DELETE');
    },
  };
}
