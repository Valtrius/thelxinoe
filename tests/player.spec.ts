import { test, expect, type Page, type Route } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmdirSync,
  unlinkSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { createServer, type ServerResponse } from 'node:http';
import { join } from 'node:path';
import { freezeClock } from './helpers/clock';
import { responseGate } from './helpers/response-gate';
import { apiVersion } from '../frontend/api-version.mjs';

// Exercise the real player with decoded media and a controlled server boundary.
// This suite starts its own Vite server and never touches an account or deployment.
const title = 'A journey through the mountains';
// A sign in the middle of the picture during the first second.
const styledScript = String.raw`[Script Info]
ScriptType: v4.00+
PlayResX: 960
PlayResY: 540

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Sign,Liberation Sans,40,&H0000FFFF,&H000000FF,&H00000000,&H00000000,1,0,0,0,100,100,0,0,1,2,0,5,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:01.00,Sign,,0,0,0,,{\pos(480,270)}Fixture sign
`;
let mp4: Buffer,
  portrait: Buffer,
  segment: Buffer,
  shortSegment: Buffer,
  wav: Buffer,
  sheet: Buffer;
// Separate video and audio files shaped like YouTube's: an initialization
// segment, a `sidx` fragment index, then keyframe-aligned fragments.
let original: Record<'video' | 'audio', Buffer>;
function fragmentIndex(file: Buffer) {
  for (let offset = 0; offset < file.length;) {
    const size = file.readUInt32BE(offset);
    if (file.toString('latin1', offset + 4, offset + 8) !== 'sidx') {
      offset += size;
      continue;
    }
    // Version 1 widens the earliest presentation time and first offset.
    const wide = file[offset + 8] !== 0;
    const timescale = file.readUInt32BE(offset + 16);
    const first = wide
      ? Number(file.readBigUInt64BE(offset + 28))
      : file.readUInt32BE(offset + 24);
    const references = offset + (wide ? 36 : 28);
    const count = file.readUInt16BE(references + 2);
    let start = offset + size + first;
    const fragments = Array.from({ length: count }, (_, index) => {
      const at = references + 4 + index * 12;
      const fragment = {
        offset: start,
        size: file.readUInt32BE(at) & 0x7fffffff,
        duration: file.readUInt32BE(at + 4) / timescale,
      };
      start += fragment.size;
      return fragment;
    });
    return { init: file.subarray(0, offset), fragments };
  }
  throw new Error('Missing fragment index');
}
/** The server's byte-range playlist for one track of an indexed session. */
function indexedPlaylist(track: 'video' | 'audio') {
  const { fragments } = fragmentIndex(original[track]);
  return [
    '#EXTM3U',
    '#EXT-X-VERSION:7',
    '#EXT-X-PLAYLIST-TYPE:VOD',
    `#EXT-X-TARGETDURATION:${Math.ceil(Math.max(...fragments.map((f) => f.duration)))}`,
    '#EXT-X-MEDIA-SEQUENCE:0',
    '#EXT-X-INDEPENDENT-SEGMENTS',
    `#EXT-X-MAP:URI="../../remote/${track}-init?grant=fixture"`,
    ...fragments.flatMap((f) => [
      `#EXTINF:${f.duration.toFixed(6)},`,
      `#EXT-X-BYTERANGE:${f.size}@${f.offset}`,
      `../../remote/${track}?grant=fixture`,
    ]),
    '#EXT-X-ENDLIST',
    '',
  ].join('\n');
}
test.beforeAll(() => {
  const directory = mkdtempSync(join(tmpdir(), 'thelxinoe-player-'));
  const file = join(directory, 'fixture.mp4');
  const fragmented = [
    '-movflags',
    '+frag_keyframe+empty_moov+default_base_moof+global_sidx',
  ];
  for (const [name, args] of [
    [
      'video.mp4',
      [
        '-f',
        'lavfi',
        '-i',
        'testsrc2=size=960x540:rate=12',
        '-t',
        '60',
        '-c:v',
        'libx264',
        '-preset',
        'ultrafast',
        '-g',
        '24',
        '-pix_fmt',
        'yuv420p',
        '-an',
        ...fragmented,
      ],
    ],
    [
      'audio.m4a',
      [
        '-f',
        'lavfi',
        '-i',
        'sine=frequency=440:sample_rate=48000',
        '-t',
        '60',
        '-c:a',
        'aac',
        '-vn',
        '-frag_duration',
        '4000000',
        '-movflags',
        '+empty_moov+default_base_moof+global_sidx',
      ],
    ],
  ] as const) {
    const output = join(directory, name);
    execFileSync(
      'ffmpeg',
      ['-hide_banner', '-loglevel', 'error', ...args, '-f', 'mp4', output],
      { windowsHide: true },
    );
    original = {
      ...original,
      [name.startsWith('video') ? 'video' : 'audio']: readFileSync(output),
    };
    unlinkSync(output);
  }
  try {
    execFileSync(
      'ffmpeg',
      [
        '-hide_banner',
        '-loglevel',
        'error',
        '-f',
        'lavfi',
        '-i',
        'color=c=0x243841:size=960x540:rate=12',
        '-t',
        '60',
        '-an',
        '-c:v',
        'libx264',
        '-preset',
        'ultrafast',
        '-g',
        '24',
        '-pix_fmt',
        'yuv420p',
        '-movflags',
        '+faststart',
        '-f',
        'mp4',
        file,
      ],
      { windowsHide: true, maxBuffer: 8 * 1024 * 1024 },
    );
    mp4 = readFileSync(file);
    portrait = execFileSync(
      'ffmpeg',
      [
        '-hide_banner',
        '-loglevel',
        'error',
        '-f',
        'lavfi',
        '-i',
        'color=c=0x243841:size=270x480:rate=12',
        '-t',
        '10',
        '-an',
        '-c:v',
        'libx264',
        '-preset',
        'ultrafast',
        '-pix_fmt',
        'yuv420p',
        '-movflags',
        'frag_keyframe+empty_moov',
        '-f',
        'mp4',
        'pipe:1',
      ],
      { windowsHide: true, maxBuffer: 8 * 1024 * 1024 },
    );
  } finally {
    try {
      unlinkSync(file);
    } finally {
      rmdirSync(directory);
    }
  }
  segment = execFileSync(
    'ffmpeg',
    [
      '-hide_banner',
      '-loglevel',
      'error',
      '-i',
      'pipe:0',
      '-c',
      'copy',
      '-f',
      'mpegts',
      'pipe:1',
    ],
    { input: mp4, windowsHide: true, maxBuffer: 8 * 1024 * 1024 },
  );
  // PCM fits the gapless music player's in-memory decoding.
  wav = execFileSync(
    'ffmpeg',
    [
      '-v',
      'error',
      '-f',
      'lavfi',
      '-i',
      'sine=frequency=440:sample_rate=8000',
      '-t',
      '30',
      '-c:a',
      'pcm_s16le',
      '-f',
      'wav',
      'pipe:1',
    ],
    { windowsHide: true },
  );
  shortSegment = execFileSync(
    'ffmpeg',
    [
      '-v',
      'error',
      '-i',
      'pipe:0',
      '-t',
      '4',
      '-c',
      'copy',
      '-f',
      'mpegts',
      'pipe:1',
    ],
    { input: mp4, windowsHide: true },
  );
  // A trickplay sheet of the 60 s fixture: 320×180 thumbnails, one every 10 s.
  sheet = execFileSync(
    'ffmpeg',
    [
      '-v',
      'error',
      '-f',
      'lavfi',
      '-i',
      'testsrc2=size=320x180:rate=1',
      '-t',
      '60',
      '-vf',
      'fps=1/10,tile=10x10',
      '-frames:v',
      '1',
      '-f',
      'image2pipe',
      '-c:v',
      'mjpeg',
      'pipe:1',
    ],
    { windowsHide: true },
  );
  mkdirSync('.local/player-ui', { recursive: true });
});
test.afterEach(async ({ page }) => {
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});

function gate(hold: boolean) {
  let release!: () => void;
  const promise = new Promise<void>((resolve) => {
    release = resolve;
  });
  if (!hold) release();
  return { promise, release };
}
async function fixture(
  page: Page,
  options: {
    hold?: boolean;
    mode?: string;
    live?: boolean;
    fail?: boolean;
    app?: boolean;
    playerHeight?: number | null;
    subtitles?: boolean;
    /** A styled track and a forced picture track, which is burned in. */
    styled?: boolean;
    qualities?: { value: string; label: string }[];
    autoQuality?: string;
    /** The stream offers both orientations and starts in this one. */
    orientation?: 'horizontal' | 'vertical';
    /** The file is a vertical picture. */
    portrait?: boolean;
    /** The vertical renditions, which fall back to their first when one is missing. */
    verticalQualities?: { value: string; label: string }[];
    local?: boolean;
    stalled?: boolean;
    // The transcode's playlist is gone: until a seek restarts it, or for good.
    lost?: 'once' | 'always';
    tools?: 'metadata' | 'playback';
    music?: boolean;
    gapless?: boolean;
    indexed?: boolean;
    failProgress?: 'network' | number;
    chapters?: { start: number; title: string | null }[];
    trickplay?: boolean;
    /** Answers for the music track's file. */
    track?: (route: Route) => unknown;
    /** A second track follows in the music queue. */
    queue?: boolean;
    /** The music track's artwork is far larger than the screen. */
    artwork?: boolean;
    /** The music queue opens as it was left, this far into its track. */
    parked?: number;
  } = {},
) {
  const metadata = gate(!!options.hold),
    preparation = gate(!!options.hold),
    media = gate(!!options.hold);
  const state = {
    metadata,
    preparation,
    media,
    starts: [] as {
      media_id: string;
      position: number;
      orientation?: string;
      options: {
        quality: string;
        subtitle: string | null;
        capabilities: { burn_subtitles?: boolean };
      };
    }[],
    preferenceSaves: [] as { subtitle_size: number }[],
    seeks: [] as number[],
    ranges: [] as string[],
    // Byte ranges of the indexed media that wait for a release.
    held: {
      test: (() => false) as (track: string, offset: number) => boolean,
      ...gate(true),
    },
    progress: [] as {
      state: string;
      position: number;
      active_seconds: number;
    }[],
    // Progress requests fail while this is set, and are counted either way.
    failProgress: options.failProgress,
    progressAttempts: 0,
    errors: [] as string[],
    savedVolume: 0.31,
    volumeSaves: [] as number[],
    savedHeight: options.playerHeight ?? null,
    fail: options.fail ?? false,
    stalled: options.stalled ?? false,
    toolsPreparing: !!options.tools,
    toolsFailed: false,
    resolvePreparing: false,
    autoQuality: options.autoQuality ?? '1080p',
    sheets: 0,
  };
  page.on('pageerror', (error) => state.errors.push(error.message));
  const videos = Array.from({ length: 80 }, (_, i) => ({
    videoId: `video${i}`,
    channelId: 'channel',
    channelName: 'Fixture channel',
    title: `Video ${i}`,
    thumbnailUrl:
      'data:image/svg+xml,%3Csvg xmlns="http://www.w3.org/2000/svg"/%3E',
    publishedAt: '2026-09-21T00:00:00Z',
    durationSeconds: 60,
    isLive: false,
    isUpcoming: false,
    isLiveReplay: false,
    broadcastState: 'none',
    positionSeconds: 0,
    watchedPercentage: 0,
    isWatched: false,
  }));
  await page.route('**/api/v1/**', async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/api/v1/online/youtube/resolve' && state.resolvePreparing)
      return route.fulfill({
        status: 503,
        json: {
          error: {
            code: 'tools_preparing',
            message: 'Waiting for playback tools…',
          },
        },
      });
    if (options.app) {
      if (path === '/api/v1/online/providers')
        return route.fulfill({
          json: { youtube: true, twitch: true, kick: true },
        });
      if (path === '/api/v1/health')
        return route.fulfill({ json: { api_version: apiVersion() } });
      if (path === '/api/v1/setup')
        return route.fulfill({ json: { setup_required: false } });
      if (path === '/api/v1/me/attention')
        return route.fulfill({ json: { items: [] } });
      if (path === '/api/v1/auth/me')
        return route.fulfill({
          json: {
            user: {
              id: 'fixture',
              username: 'Viewer',
              role: 'user',
              timezone: 'UTC',
            },
          },
        });
      if (path === '/api/v1/auth/event-ticket')
        return route.fulfill({
          status: 503,
          json: { error: { message: 'Events disabled in fixture' } },
        });
      if (path === '/api/v1/online/twitch' || path === '/api/v1/online/youtube')
        return route.fulfill({
          json: {
            configured: true,
            account: {
              status: 'connected',
              updated_at: 0,
            },
            sync: {},
          },
        });
      if (path === '/api/v1/online/kick')
        return route.fulfill({
          json: {
            configured: true,
            items: videos.map((_, i) => ({
              slug: `channel${i}`,
              title,
              category: 'Travel',
              live: true,
              viewers: 80 - i,
              updated_at: 0,
              error: null,
              tags: ['Fun', 'Fun', 'Hiking'],
            })),
          },
        });
      if (path === '/api/v1/online/youtube/watchlists')
        return route.fulfill({
          json: [
            {
              id: 1,
              name: 'Watch Later',
              isDefault: true,
              autoDownload: false,
              autoRemoveWatched: false,
              sortMode: 'manual',
              sortDirection: 'desc',
              createdAt: '',
              updatedAt: '',
              items: videos.map((video, manualPosition) => ({
                video,
                manualPosition,
                addedAt: '',
              })),
            },
          ],
        });
      if (path === '/api/v1/online/youtube/browse')
        return route.fulfill({
          json: {
            items: videos,
            page: 0,
            pageSize: 80,
            hasMore: false,
            channels: [],
            counts: {
              all: 80,
              unwatched: 80,
              inProgress: 0,
              watched: 0,
              shorts: 0,
              live: 0,
              liveReplays: 0,
              upcoming: 0,
              subscribedChannelCount: 1,
            },
          },
        });
      if (path === '/api/v1/online/twitch/feed')
        return route.fulfill({
          json: {
            items: Array.from({ length: 30 }, (_, i) => ({
              id: String(i),
              login: `channel${i}`,
              display_name: `Channel ${i}`,
              title,
              category: 'Travel',
              viewers: 30 - i,
              started_at: '2026-09-21T00:00:00Z',
            })),
          },
        });
      if (path === '/api/v1/online/twitch/channels') {
        const { channel } = route.request().postDataJSON();
        if (channel === 'offlinechannel')
          return route.fulfill({
            status: 409,
            json: {
              error: {
                code: 'conflict',
                message: 'offlinechannel is offline or does not exist',
              },
            },
          });
        return route.fulfill({
          json: {
            id: '99',
            login: 'otherchannel',
            display_name: 'OtherChannel',
            title,
            category: 'Art',
            viewers: 3,
            started_at: '2026-09-21T00:00:00Z',
          },
        });
      }
    }
    if (path.endsWith('/me/appearance')) {
      if (route.request().method() === 'PATCH') {
        const change = route.request().postDataJSON();
        if (change.audio_volume !== undefined)
          state.volumeSaves.push(change.audio_volume);
        state.savedVolume = change.audio_volume ?? state.savedVolume;
        if ('player_height' in change) state.savedHeight = change.player_height;
      }
      return route.fulfill({
        json: {
          theme: 'dark',
          audio_volume: state.savedVolume,
          player_height: state.savedHeight,
        },
      });
    }
    if (path === '/api/v1/playback/preferences') {
      if (route.request().method() === 'PUT')
        state.preferenceSaves.push(route.request().postDataJSON());
      return route.fulfill({
        json: { quality: 'auto', subtitles: false, subtitle_size: 1 },
      });
    }
    if (path.startsWith('/api/v1/catalog/') && path.endsWith('/playback')) {
      if (options.tools === 'metadata' && state.toolsPreparing)
        return route.fulfill({
          status: 503,
          json: {
            error: {
              code: 'tools_preparing',
              message: 'Waiting for playback tools…',
            },
          },
        });
      if (state.toolsFailed)
        return route.fulfill({
          status: 409,
          json: {
            error: { code: 'conflict', message: 'Playback tools need repair.' },
          },
        });
      await metadata.promise;
      return route.fulfill({
        json: {
          sources: options.gapless
            ? [
                {
                  id: 'fixture-file',
                  size: wav.length,
                  duration: 30,
                  tracks: [{ kind: 'audio', codec: 'pcm_s16le' }],
                },
              ]
            : [],
          preferences: { quality: 'auto', subtitles: false },
          progress: [],
          watched: false,
        },
      });
    }
    if (path === '/api/v1/playback') {
      if (options.tools === 'playback' && state.toolsPreparing)
        return route.fulfill({
          status: 503,
          json: {
            error: {
              code: 'tools_preparing',
              message: 'Waiting for playback tools…',
            },
          },
        });
      const input = route.request().postDataJSON();
      state.starts.push(input);
      const burned = input.options.subtitle === 'embedded-3';
      const vertical =
        input.orientation === 'vertical'
          ? options.verticalQualities
          : undefined;
      await preparation.promise;
      if (state.fail)
        return route.fulfill({
          status: 503,
          json: {
            error: {
              code: 'fixture',
              message: 'The stream is temporarily unavailable.',
            },
          },
        });
      return route.fulfill({
        json: {
          id: input.media_id === 'second' ? 'second' : 'fixture',
          qualities: vertical ?? options.qualities,
          quality: options.local
            ? undefined
            : input.options.quality === 'auto'
              ? state.autoQuality
              : vertical &&
                  !vertical.some(({ value }) => value === input.options.quality)
                ? vertical[0].value
                : input.options.quality,
          orientation: options.orientation
            ? (input.orientation ?? options.orientation)
            : null,
          mode: burned ? 'transcode' : (options.mode ?? 'direct'),
          ...(burned && {
            encoding: { video: true, audio: false, subtitle: 3 },
            conversion_reason: 'Picture subtitles are burned into the video',
          }),
          live: options.live ?? false,
          url: burned
            ? '/fixture/index.m3u8'
            : options.indexed
              ? '/api/v1/playback/fixture/hls/source/index.m3u8?grant=fixture'
              : options.gapless
                ? '/fixture/track.wav'
                : options.mode === 'remux'
                  ? '/fixture/index.m3u8'
                  : '/fixture/video.mp4',
          position: input.position ?? 0,
          duration: 60,
          timeline_start: 0,
          video: true,
          tracks: [],
          subtitles: [
            // Embedded picture tracks come before sidecar text ones.
            ...(options.styled
              ? [
                  {
                    id: 'embedded-3',
                    language: 'en',
                    title: 'DVD',
                    codec: 'dvd_subtitle',
                    forced: true,
                    url: null,
                  },
                ]
              : []),
            ...(options.subtitles || options.styled
              ? [
                  {
                    id: 'english',
                    language: 'en',
                    title: 'English',
                    url: '/fixture/subtitles.vtt',
                  },
                ]
              : []),
            ...(options.styled
              ? [
                  {
                    id: 'styled',
                    language: 'en',
                    title: 'Signs',
                    codec: 'ass',
                    url: '/fixture/styled?grant=fixture',
                  },
                ]
              : []),
          ],
          fonts: options.styled ? ['/fixture/font?grant=fixture'] : [],
          selected_subtitle: input.options.subtitle ?? 'off',
          options: input.options,
          chapters: options.chapters ?? [],
          trickplay: options.trickplay
            ? {
                width: 320,
                height: 180,
                columns: 10,
                rows: 10,
                interval: 10,
                count: 6,
                sheets: ['/fixture/trickplay/0?grant=fixture'],
              }
            : null,
          probe: {
            streams: [
              {
                codec_type: 'video',
                ...(options.portrait
                  ? { width: 270, height: 480 }
                  : { height: 540 }),
                avg_frame_rate: '12/1',
              },
            ],
          },
          replay_gain: 'off',
        },
      });
    }
    if (path.endsWith('/seek')) {
      const { position } = route.request().postDataJSON();
      state.seeks.push(position);
      return route.fulfill({
        json: {
          url: `/fixture/index.m3u8?at=${position}`,
          timeline_start: position,
          position,
        },
      });
    }
    const indexed =
      /\/playback\/fixture\/(?:hls\/source\/(index|video|audio)\.m3u8|remote\/(video|audio)(-init)?)$/.exec(
        path,
      );
    if (options.indexed && indexed) {
      const [, playlist, track, init] = indexed;
      const type = 'application/vnd.apple.mpegurl';
      if (playlist === 'index') {
        // The codec string the provider declares for its file.
        const avc = original.video.indexOf('avcC') + 5;
        const codec = original.video
          .subarray(avc, avc + 3)
          .toString('hex')
          .toUpperCase();
        return route.fulfill({
          contentType: type,
          body: `#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio",NAME="Original",DEFAULT=YES,AUTOSELECT=YES,URI="audio.m3u8?grant=fixture"\n#EXT-X-STREAM-INF:BANDWIDTH=1500000,CODECS="avc1.${codec},mp4a.40.2",RESOLUTION=960x540,FRAME-RATE=12.000,AUDIO="audio"\nvideo.m3u8?grant=fixture\n`,
        });
      }
      if (playlist)
        return route.fulfill({
          contentType: type,
          body: indexedPlaylist(playlist as 'video' | 'audio'),
        });
      const file = original[track as 'video' | 'audio'];
      const contentType = track === 'video' ? 'video/mp4' : 'audio/mp4';
      if (init)
        return route.fulfill({ contentType, body: fragmentIndex(file).init });
      const [, from, to] = /^bytes=(\d+)-(\d+)$/.exec(
        route.request().headers().range ?? '',
      )!;
      state.ranges.push(`${track}:${from}`);
      if (state.held.test(track, Number(from))) await state.held.promise;
      // A held request may have been abandoned by a seek meanwhile.
      return route
        .fulfill({
          status: 206,
          contentType,
          headers: {
            'Accept-Ranges': 'bytes',
            'Content-Range': `bytes ${from}-${to}/${file.length}`,
          },
          body: file.subarray(Number(from), Number(to) + 1),
        })
        .catch(() => {});
    }
    if (path.endsWith('/progress')) {
      state.progressAttempts++;
      if (state.failProgress === 'network')
        return route.abort('internetdisconnected');
      if (state.failProgress)
        return route.fulfill({
          status: state.failProgress,
          json: {
            error: { code: 'fixture', message: 'Playback session refused.' },
          },
        });
      state.progress.push(route.request().postDataJSON());
    }
    return route.fulfill({ json: {} });
  });
  await page.route(
    /\/fixture\/(?:video\.mp4|index\.m3u8|segment\.ts)(?:\?.*)?$/,
    async (route) => {
      await media.promise;
      const url = new URL(route.request().url());
      const range = route.request().headers().range;
      const file = options.portrait ? portrait : mp4;
      if (url.pathname.endsWith('.mp4') && range) {
        const [, from, to] = /^bytes=(\d+)-(\d*)$/.exec(range)!;
        const start = Number(from),
          end = to ? Math.min(Number(to), file.length - 1) : file.length - 1;
        return route.fulfill({
          status: 206,
          contentType: 'video/mp4',
          headers: {
            'Accept-Ranges': 'bytes',
            'Content-Range': `bytes ${start}-${end}/${file.length}`,
          },
          body: file.subarray(start, end + 1),
        });
      }
      if (
        url.pathname.endsWith('.m3u8') &&
        (options.lost === 'always' ||
          (options.lost === 'once' && !url.searchParams.has('at')))
      )
        return route.fulfill({ status: 404, body: '' });
      if (url.pathname.endsWith('.m3u8'))
        return route.fulfill({
          contentType: 'application/vnd.apple.mpegurl',
          body: state.stalled
            ? '#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4,\nsegment.ts\n'
            : '#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:60\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:60,\nsegment.ts\n#EXT-X-ENDLIST\n',
        });
      return route.fulfill({
        contentType: url.pathname.endsWith('.ts') ? 'video/mp2t' : 'video/mp4',
        body: url.pathname.endsWith('.ts')
          ? state.stalled
            ? shortSegment
            : segment
          : file,
      });
    },
  );
  await page.route('**/fixture/trickplay/0?grant=fixture', (route) => {
    state.sheets++;
    return route.fulfill({ contentType: 'image/jpeg', body: sheet });
  });
  await page.route('**/fixture/styled?*', (route) =>
    new URL(route.request().url()).searchParams.get('format') === 'ass'
      ? route.fulfill({ contentType: 'text/x-ssa', body: styledScript })
      : route.fulfill({
          contentType: 'text/vtt',
          body: 'WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nFixture sign\n',
        }),
  );
  await page.route('**/fixture/font?*', (route) =>
    route.fulfill({
      contentType: 'application/octet-stream',
      body: readFileSync('frontend/node_modules/jassub/dist/default.woff2'),
    }),
  );
  await page.route('**/fixture/track.wav', (route) =>
    options.track
      ? options.track(route)
      : route.fulfill({ contentType: 'audio/wav', body: wav }),
  );
  await page.route('https://fixture.invalid/art.svg', (route) =>
    route.fulfill({
      contentType: 'image/svg+xml',
      body: '<svg xmlns="http://www.w3.org/2000/svg" width="3000" height="6000"><rect width="3000" height="6000" fill="teal"/></svg>',
    }),
  );
  await page.route('**/fixture/subtitles.vtt', (route) =>
    route.fulfill({
      contentType: 'text/vtt',
      body: 'WEBVTT\n\n00:00:00.000 --> 00:00:59.000 line:50%\nFixture subtitle\n',
    }),
  );
  await page.route('**/player-test*', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1"></head><body style="margin:0;padding:${options.app ? 0 : 16}px"><main id="fixture-root"></main>
      <script type="module">
        import { mount, unmount } from '/node_modules/.vite/deps/svelte.js';
        import Player from '/src/lib/Player.svelte';
        import App from '/src/App.svelte';
        import MusicDock from '/src/lib/music/MusicDock.svelte';
        import { loadAppearance, acceptAppearance } from '/src/lib/appearance.ts';
        import '/src/app.css';
        await loadAppearance('fixture');
        globalThis.__acceptAppearance = acceptAppearance;
        const app = ${
          options.app
            ? "mount(App, { target: document.querySelector('#fixture-root') })"
            : `mount(${options.music ? 'MusicDock' : 'Player'}, { target: document.querySelector('#fixture-root'), props: {
          choice: {
            id: 'fixture',
            title: ${JSON.stringify(title)},
            kind: ${JSON.stringify(options.music ? 'track' : 'movie')},
            artwork_url: ${options.artwork ? "'https://fixture.invalid/art.svg'" : 'undefined'},
            queue: ${
              options.queue
                ? `[{ id: 'fixture', title: ${JSON.stringify(title)}, kind: 'track' }, { id: 'second', title: 'Second track', kind: 'track' }]`
                : 'undefined'
            },
            ...${
              options.parked === undefined
                ? '{}'
                : `{ position: ${options.parked}, duration: 30, parked: { repeat: 'off', shuffled: false } }`
            },
          }, closed: () => unmount(app, { outro: true })
        }})`
        };
      </script></body></html>`,
    }),
  );
  await page.goto(`/player-test${options.app ? '?section=Twitch' : ''}`);
  return state;
}
async function decoded(page: Page) {
  await expect
    .poll(() =>
      page
        .locator('video')
        .evaluate(
          (video: HTMLVideoElement) =>
            video.getVideoPlaybackQuality().totalVideoFrames,
        ),
    )
    .toBeGreaterThan(0);
  await expect(page.getByRole('status')).toHaveCount(0);
}
async function revealedPlayer(page: Page) {
  await page
    .getByRole('region', { name: 'Media player' })
    .evaluate(async (element) => {
      await Promise.all(
        element
          .getAnimations({ subtree: true })
          .filter(
            (animation) =>
              animation.effect?.getTiming().iterations !== Infinity,
          )
          .map((animation) => animation.finished.catch(() => {})),
      );
    });
}

for (const tools of ['metadata', 'playback'] as const) {
  test(`player waits for tools during ${tools} and starts automatically`, async ({
    page,
  }, testInfo) => {
    const state = await fixture(page, { tools });
    await expect(page.getByRole('status')).toContainText(
      'Waiting for playback tools…',
    );
    await expect(page.locator('.loading-spinner')).toBeVisible();
    expect(state.starts).toEqual([]);
    await revealedPlayer(page);
    await testInfo.attach('waiting-for-tools', {
      body: await page.screenshot(),
      contentType: 'image/png',
    });
    state.toolsPreparing = false;
    await decoded(page);
    await expect.poll(() => state.starts.length).toBe(1);
    expect(state.errors).toEqual([]);
    await testInfo.attach('automatic-playback', {
      body: await page.screenshot(),
      contentType: 'image/png',
    });
  });
}

test('closing a player waiting for tools cancels its pending playback', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { tools: 'metadata' });
  await expect(page.getByRole('status')).toContainText(
    'Waiting for playback tools…',
  );
  await page.getByRole('button', { name: 'Close player' }).click();
  await expect(page.getByRole('region', { name: 'Media player' })).toHaveCount(
    0,
  );
  state.toolsPreparing = false;
  await page.waitForTimeout(1500);
  expect(state.starts).toEqual([]);
  expect(state.errors).toEqual([]);
  await testInfo.attach('closed-without-playback', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('choosing another item while waiting only starts the latest item', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { tools: 'metadata', app: true });
  await page
    .getByRole('button', { name: 'Watch Channel 0', exact: true })
    .click();
  await expect(
    page.getByRole('status').filter({ hasText: 'Waiting for playback tools…' }),
  ).toBeVisible();
  await page
    .getByRole('button', { name: 'Watch Channel 1', exact: true })
    .click();
  state.toolsPreparing = false;
  await decoded(page);
  expect(state.starts.map((item) => item.media_id)).toEqual(['twitch:1']);
  expect(state.errors).toEqual([]);
  await testInfo.attach('latest-item-playing', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('a Twitch channel name or URL plays a channel outside the followed feed', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { app: true });
  const input = page.getByLabel('Twitch channel', { exact: true });
  await input.fill('offlinechannel');
  await page.getByRole('button', { name: 'Watch', exact: true }).click();
  await expect(
    page.getByText('offlinechannel is offline or does not exist'),
  ).toBeVisible();
  await expect(input).toHaveValue('offlinechannel');
  await input.fill('https://www.twitch.tv/otherchannel');
  await page.getByRole('button', { name: 'Watch', exact: true }).click();
  await decoded(page);
  await expect(input).toHaveValue('');
  expect(state.starts.map((item) => item.media_id)).toEqual(['twitch:99']);
  expect(state.errors).toEqual([]);
  await testInfo.attach('unfollowed-channel-playing', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

test('a YouTube link opens a cancelable player while its tools are preparing', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { app: true });
  state.resolvePreparing = true;
  await expect(
    page.getByRole('button', { name: 'Watch Channel 0', exact: true }),
  ).toBeVisible();
  await page.evaluate(() => {
    const link = document.createElement('a');
    link.href = 'https://www.youtube.com/watch?v=abcdefghijk';
    link.textContent = 'Linked video';
    document.body.append(link);
    link.click();
  });
  await expect(
    page.getByRole('region', { name: 'Media player' }),
  ).toBeVisible();
  await expect(
    page.getByRole('status').filter({ hasText: 'Waiting for playback tools…' }),
  ).toBeVisible();
  await revealedPlayer(page);
  await testInfo.attach('linked-video-waiting', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  await page.getByRole('button', { name: 'Close player' }).click();
  state.resolvePreparing = false;
  await expect(page.getByRole('region', { name: 'Media player' })).toHaveCount(
    0,
  );
  await page.waitForTimeout(1500);
  expect(state.starts).toEqual([]);
  expect(state.errors).toEqual([]);
});

test('failed tool preparation replaces the spinner with a retryable error', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { tools: 'metadata' });
  await expect(page.getByRole('status')).toContainText(
    'Waiting for playback tools…',
  );
  state.toolsPreparing = false;
  state.toolsFailed = true;
  await expect(page.getByRole('alert')).toContainText(
    'Playback tools need repair.',
  );
  await expect(page.getByRole('status')).toHaveCount(0);
  await testInfo.attach('tool-failure', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  state.toolsFailed = false;
  await page.getByRole('button', { name: 'Retry playback' }).click();
  await decoded(page);
  expect(state.errors).toEqual([]);
});

// A track the browser cannot decode in memory streams in the same queue.
test('music waits for tools and streams a track it cannot decode in memory', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, { tools: 'metadata', music: true });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect(music.getByRole('status')).toContainText(
    'Waiting for playback tools…',
  );
  await expect(music.getByRole('status').locator('svg')).toBeVisible();
  await testInfo.attach('music-waiting-for-tools', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
  state.toolsPreparing = false;
  await expect(
    music.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  const position = () =>
    music
      .getByLabel('Music position')
      .evaluate((input: HTMLInputElement) => Number(input.value));
  await expect.poll(position).toBeGreaterThan(0.5);
  await expect(music.getByRole('status')).not.toContainText('Waiting');
  expect(state.errors).toEqual([]);
});

test('failed progress reports keep the gapless music queue playing until the server refuses the session', async ({
  page,
}) => {
  const state = await fixture(page, {
    music: true,
    gapless: true,
    failProgress: 'network',
  });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect(
    music.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  await expect.poll(() => state.progressAttempts).toBeGreaterThan(0);
  const position = () =>
    music
      .getByLabel('Music position')
      .evaluate((input: HTMLInputElement) => Number(input.value));
  const at = await position();
  await expect.poll(position).toBeGreaterThan(at + 0.5);
  state.failProgress = 503;
  const attempts = state.progressAttempts;
  await music.getByRole('button', { name: 'Pause', exact: true }).click();
  await expect.poll(() => state.progressAttempts).toBeGreaterThan(attempts);
  await music.getByRole('button', { name: 'Play', exact: true }).click();
  const resumed = await position();
  await expect.poll(position).toBeGreaterThan(resumed + 0.5);
  await expect(music.getByRole('alert')).toHaveCount(0);
  state.failProgress = 404;
  await music.getByRole('button', { name: 'Pause', exact: true }).click();
  await music.getByRole('button', { name: 'Play', exact: true }).click();
  await expect(music.getByRole('alert')).toContainText(
    'Playback session refused.',
  );
  expect(state.errors).toEqual([]);
});

test('moving to the next track silences the playing one without waiting for its report', async ({
  page,
}) => {
  const state = await fixture(page, { music: true, gapless: true });
  const music = page.getByRole('region', { name: 'Music player' });
  const position = () =>
    music
      .getByLabel('Music position')
      .evaluate((input: HTMLInputElement) => Number(input.value));
  // Repeating the queue makes its only track the next one.
  await music.getByRole('button', { name: 'Repeat off', exact: true }).click();
  await expect.poll(position).toBeGreaterThan(2);
  let held = 0;
  let release!: () => void;
  const answered = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/api/v1/playback/*/progress', async (route) => {
    if (route.request().postDataJSON()?.state === 'stopped') {
      held++;
      await answered;
    }
    return route.fallback();
  });
  await music.getByRole('button', { name: 'Next track', exact: true }).click();
  await expect.poll(() => held).toBe(1);
  await expect.poll(position).toBeLessThan(1);
  release();
  expect(state.errors).toEqual([]);
});

/** A tone of `seconds`, as a file the music player can decode or stream. */
const toneFile = (seconds: number) =>
  execFileSync(
    'ffmpeg',
    [
      '-v',
      'error',
      '-f',
      'lavfi',
      '-i',
      'sine=frequency=440:sample_rate=8000',
      '-t',
      String(seconds),
      '-c:a',
      'pcm_s16le',
      '-f',
      'wav',
      'pipe:1',
    ],
    { windowsHide: true },
  );
type MusicProbe = {
  elements: HTMLAudioElement[];
  ends: number[];
  starts: { when: number; at: number }[];
  context?: AudioContext;
  handlers: Record<string, (details?: { seekTime?: number }) => void>;
};
/** Records the music player's audio elements, schedules and system controls. */
async function probeMusic(page: Page) {
  await page.addInitScript(() => {
    const probe: MusicProbe = {
      elements: [],
      ends: [],
      starts: [],
      handlers: {},
    };
    Object.assign(window, { musicProbe: probe });
    const NativeContext = window.AudioContext;
    window.AudioContext = class extends NativeContext {
      constructor(options?: AudioContextOptions) {
        super(options);
        probe.context = this;
      }
    };
    const NativeAudio = window.Audio;
    window.Audio = function (src?: string) {
      const element = new NativeAudio(src);
      probe.elements.push(element);
      element.addEventListener('ended', () =>
        probe.ends.push(probe.context!.currentTime),
      );
      return element;
    } as unknown as typeof Audio;
    const start = AudioBufferSourceNode.prototype.start;
    AudioBufferSourceNode.prototype.start = function (
      ...args: [number?, number?, number?]
    ) {
      probe.starts.push({ when: args[0] ?? 0, at: this.context.currentTime });
      return start.apply(this, args);
    };
    const set = navigator.mediaSession.setActionHandler;
    navigator.mediaSession.setActionHandler = function (action, handler) {
      if (handler) probe.handlers[action] = handler as never;
      else delete probe.handlers[action];
      return set.call(this, action, handler);
    };
  });
  const read = <T>(pick: (probe: MusicProbe) => T) =>
    page.evaluate(`(${pick})(window.musicProbe)`) as Promise<Awaited<T>>;
  return {
    read,
    action: (name: string, details?: { seekTime: number }) =>
      page.evaluate(
        ([name, details]) =>
          (window as unknown as { musicProbe: MusicProbe }).musicProbe.handlers[
            name as string
          ](details as never),
        [name, details] as const,
      ),
    metadata: () =>
      page.evaluate(() => navigator.mediaSession.metadata?.title ?? null),
    playing: () =>
      read((probe) => probe.elements.filter((e) => !e.paused).length),
  };
}
const musicPosition = (page: Page) =>
  page
    .getByLabel('Music position')
    .first()
    .evaluate((input: HTMLInputElement) => Number(input.value));

test('a track whose file arrives too slowly streams, and the next follows it on the audio clock', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  const file = toneFile(6);
  const stream = gate(true);
  let downloads = 0;
  const state = await fixture(page, {
    music: true,
    gapless: true,
    track: async (route) => {
      if (route.request().resourceType() === 'fetch') {
        // The first download never arrives; the next track's does.
        if (++downloads === 1) return;
        return route.fulfill({ contentType: 'audio/wav', body: file });
      }
      await stream.promise;
      return route.fulfill({ contentType: 'audio/wav', body: file });
    },
  });
  const music = page.getByRole('region', { name: 'Music player' });
  // It waits for a few seconds of the file, never for all of it.
  await expect(music.getByRole('status')).toContainText('Buffering');
  await expect(music.getByLabel('Music position')).toBeEnabled();
  stream.release();
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(0.5);
  await expect(music.getByRole('status')).not.toContainText('Buffering');
  expect(downloads).toBe(1);
  // Repeating the queue makes its only track the next one, read in full.
  await music.getByRole('button', { name: 'Repeat off', exact: true }).click();
  await expect.poll(() => downloads).toBe(2);
  await expect
    .poll(() => probe.read((p) => p.ends.length), { timeout: 15000 })
    .toBe(1);
  const { starts, ends } = await probe.read((p) => ({
    starts: p.starts,
    ends: p.ends,
  }));
  // Put on the clock before the stream ended, for the moment it ended.
  expect(starts[0].when - starts[0].at).toBeGreaterThan(1);
  expect(Math.abs(starts[0].when - ends[0])).toBeLessThan(0.3);
  expect(state.errors).toEqual([]);
});

test('a stream whose end has not arrived holds the next track until it ends', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  const file = toneFile(4);
  let downloads = 0;
  const state = await fixture(page, {
    music: true,
    gapless: true,
    track: (route) => {
      if (route.request().resourceType() === 'fetch' && ++downloads === 1)
        return;
      return route.fulfill({ contentType: 'audio/wav', body: file });
    },
  });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(0.2);
  // Nothing past what plays has arrived, so the stream may yet stall.
  await page.evaluate(() =>
    Object.defineProperty(
      (window as unknown as { musicProbe: MusicProbe }).musicProbe.elements[0],
      'buffered',
      { get: () => ({ length: 0 }) },
    ),
  );
  await music.getByRole('button', { name: 'Repeat off', exact: true }).click();
  await expect.poll(() => downloads).toBe(2);
  await expect
    .poll(() => probe.read((p) => p.starts.length), { timeout: 15000 })
    .toBeGreaterThan(0);
  const { starts, ends } = await probe.read((p) => ({
    starts: p.starts,
    ends: p.ends,
  }));
  expect(ends).toHaveLength(1);
  expect(starts[0].at).toBeGreaterThanOrEqual(ends[0] - 0.05);
  expect(state.errors).toEqual([]);
});

test('a next track whose first byte is slow is still read in full while there is time', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  let downloads = 0;
  const state = await fixture(page, {
    music: true,
    gapless: true,
    queue: true,
    track: async (route) => {
      if (++downloads === 2)
        await new Promise((resolve) => setTimeout(resolve, 2500));
      return route.fulfill({ contentType: 'audio/wav', body: wav });
    },
  });
  await expect.poll(() => downloads).toBe(2);
  await expect
    .poll(() => probe.read((p) => p.starts.length), { timeout: 10000 })
    .toBe(2);
  // Nothing fell back to streaming, so the seam stays exact.
  expect(await probe.read((p) => p.elements.length)).toBe(0);
  const { starts } = await probe.read((p) => ({ starts: p.starts }));
  expect(starts[1].when - starts[0].when).toBeCloseTo(30, 1);
  expect(state.errors).toEqual([]);
});

/** Reads of the track file from the `from`th on stop just short of its end. */
const stallLastBytes = (page: Page, from: number) =>
  page.addInitScript(
    ([from, size]) => {
      const native = window.fetch;
      let reads = 0;
      window.fetch = (input, init) =>
        String(input).includes('/fixture/track.wav') && ++reads >= from
          ? Promise.resolve(
              new Response(
                new ReadableStream({
                  start(controller) {
                    controller.enqueue(new Uint8Array(Math.floor(size * 0.99)));
                    init!.signal!.addEventListener('abort', () =>
                      controller.error(init!.signal!.reason),
                    );
                  },
                }),
              ),
            )
          : native(input, init);
    },
    [from, wav.length],
  );

test('a file whose last bytes never arrive streams instead of holding the track back', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  await stallLastBytes(page, 1);
  const state = await fixture(page, { music: true, gapless: true });
  await expect
    .poll(() => musicPosition(page), { timeout: 8000 })
    .toBeGreaterThan(0.2);
  expect(await probe.read((p) => p.elements.length)).toBe(1);
  expect(state.errors).toEqual([]);
});

test('a next track whose last bytes never arrive streams once its turn comes', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  await stallLastBytes(page, 2);
  const state = await fixture(page, {
    music: true,
    gapless: true,
    queue: true,
  });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(0.2);
  expect(await probe.read((p) => p.elements.length)).toBe(0);
  await music.getByLabel('Music position').fill('28');
  await expect
    .poll(() => probe.read((p) => p.elements.length), { timeout: 8000 })
    .toBe(1);
  await expect.poll(() => probe.playing(), { timeout: 8000 }).toBe(1);
  await expect(music).toContainText('Second track');
  expect(state.errors).toEqual([]);
});

test('a next track still being read keeps its session', async ({ page }) => {
  await page.clock.install();
  const kept: string[] = [];
  page.on('request', (request) => {
    const session = /\/playback\/([^/]+)\/keepalive$/.exec(request.url())?.[1];
    if (session) kept.push(session);
  });
  let downloads = 0;
  const state = await fixture(page, {
    music: true,
    gapless: true,
    queue: true,
    track: (route) => {
      if (++downloads === 1)
        return route.fulfill({ contentType: 'audio/wav', body: wav });
    },
  });
  await expect.poll(() => downloads).toBe(2);
  await page.clock.fastForward(10_000);
  await expect.poll(() => kept).toContain('second');
  expect(state.errors).toEqual([]);
});

test('a stream that fails tells the user instead of waiting forever', async ({
  page,
}) => {
  const state = await fixture(page, {
    music: true,
    gapless: true,
    track: (route) =>
      route.request().resourceType() === 'fetch'
        ? undefined
        : route.fulfill({ status: 500, body: '' }),
  });
  await expect(
    page.getByRole('region', { name: 'Music player' }).getByRole('alert'),
  ).toContainText('Playback was interrupted.');
  expect(state.errors).toEqual([]);
});

test('resuming after the page slept past its sessions reads the track again from where it stopped', async ({
  page,
}) => {
  await page.clock.install();
  const state = await fixture(page, { music: true, gapless: true });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(1);
  await music.getByRole('button', { name: 'Pause', exact: true }).click();
  const paused = await musicPosition(page);
  expect(state.starts).toHaveLength(1);
  // A frozen page runs no heartbeat; the server has ended the session since.
  await page.clock.setSystemTime(Date.now() + 5 * 60_000);
  await music.getByRole('button', { name: 'Play', exact: true }).click();
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].position).toBeCloseTo(paused, 0);
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(paused);
  await expect(music.getByRole('alert')).toHaveCount(0);
  expect(state.errors).toEqual([]);
});

/** The server refuses what the track's first session reports from now on. */
const endFirstSession = (page: Page, state: { starts: unknown[] }) =>
  page.route(/\/api\/v1\/playback\/[^/]+\/(keepalive|progress)$/, (route) =>
    state.starts.length < 2
      ? route.fulfill({
          status: 404,
          json: { error: { code: 'not_found', message: 'Session ended.' } },
        })
      : route.fallback(),
  );

test('a paused queue whose session the server ended plays on from where it stopped', async ({
  page,
}) => {
  await page.clock.install();
  const state = await fixture(page, { music: true, gapless: true });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(1);
  await music.getByRole('button', { name: 'Pause', exact: true }).click();
  const paused = await musicPosition(page);
  await endFirstSession(page, state);
  let refused = false;
  page.on('response', (response) => {
    if (response.url().endsWith('/keepalive') && response.status() === 404)
      refused = true;
  });
  await page.clock.fastForward(10_000);
  await expect.poll(() => refused).toBe(true);
  await expect(music.getByRole('alert')).toHaveCount(0);
  await music.getByRole('button', { name: 'Play', exact: true }).click();
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].position).toBeCloseTo(paused, 0);
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(paused);
  await expect(music.getByRole('alert')).toHaveCount(0);
  expect(state.errors).toEqual([]);
});

for (const playing of [false, true])
  test(`a ${playing ? 'playing' : 'paused'} queue that lost the server for longer than its session reads its track again`, async ({
    page,
  }) => {
    await page.clock.install();
    const state = await fixture(page, { music: true, gapless: true });
    const music = page.getByRole('region', { name: 'Music player' });
    await expect.poll(() => musicPosition(page)).toBeGreaterThan(1);
    if (!playing)
      await music.getByRole('button', { name: 'Pause', exact: true }).click();
    let unanswered = 0;
    const offline = (route: Route) => {
      unanswered++;
      return route.abort();
    };
    await page.route('**/keepalive', offline);
    // Heartbeats keep running with nothing to answer them.
    for (let i = 0; i < 4; i++) await page.clock.fastForward(30_000);
    // Once its session has lapsed, a paused queue stops asking.
    await expect.poll(() => unanswered).toBe(playing ? 4 : 3);
    await page.unroute('**/keepalive', offline);
    await endFirstSession(page, state);
    if (playing) await page.clock.fastForward(10_000);
    else await music.getByRole('button', { name: 'Play', exact: true }).click();
    await expect.poll(() => state.starts.length).toBe(2);
    await expect(
      music.getByRole('button', { name: 'Pause', exact: true }),
    ).toBeVisible();
    await expect(music.getByRole('alert')).toHaveCount(0);
    expect(state.errors).toEqual([]);
  });

test('a queue opened as it was left reads nothing until it plays, and its controls work', async ({
  page,
}) => {
  const state = await fixture(page, {
    music: true,
    gapless: true,
    queue: true,
    parked: 12,
  });
  const music = page.getByRole('region', { name: 'Music player' });
  const play = music.getByRole('button', { name: 'Play', exact: true });
  await expect(play).toBeEnabled();
  await expect.poll(() => musicPosition(page)).toBeCloseTo(12, 0);
  await expect(music.getByRole('status')).not.toContainText('Preparing');
  expect(state.starts).toEqual([]);
  await music.getByLabel('Music position').fill('20');
  await expect.poll(() => musicPosition(page)).toBeCloseTo(20, 0);
  expect(state.starts).toEqual([]);
  await play.click();
  await expect.poll(() => state.starts.length).toBeGreaterThan(0);
  expect(state.starts[0].position).toBeCloseTo(20, 0);
  await expect(
    music.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(20);
  expect(state.errors).toEqual([]);
});

test('skipping a queue opened as it was left starts the next track from its beginning', async ({
  page,
}) => {
  const state = await fixture(page, {
    music: true,
    gapless: true,
    queue: true,
    parked: 12,
  });
  const music = page.getByRole('region', { name: 'Music player' });
  await expect(
    music.getByRole('button', { name: 'Play', exact: true }),
  ).toBeEnabled();
  await music.getByRole('button', { name: 'Next track', exact: true }).click();
  await expect.poll(() => state.starts.length).toBeGreaterThan(0);
  expect(state.starts[0]).toMatchObject({ media_id: 'second', position: 0 });
  await expect(music).toContainText('Second track');
  await expect(
    music.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  expect(state.errors).toEqual([]);
});

test('the system hears what plays while no silent stand-in plays outside Android', async ({
  page,
}) => {
  const probe = await probeMusic(page);
  await fixture(page, { music: true, gapless: true });
  await expect.poll(() => musicPosition(page)).toBeGreaterThan(0.2);
  await expect.poll(probe.metadata).toBe(title);
  expect(await probe.read((p) => p.elements.length)).toBe(0);
});

test.describe('music in the Android status drawer', () => {
  test.use({
    userAgent:
      'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36',
  });

  test('a decoded track keeps a session the system can pause and resume until the player closes', async ({
    page,
  }) => {
    const probe = await probeMusic(page);
    const state = await fixture(page, {
      music: true,
      gapless: true,
      queue: true,
    });
    const music = page.getByRole('region', { name: 'Music player' });
    const pause = music.getByRole('button', { name: 'Pause', exact: true });
    const play = music.getByRole('button', { name: 'Play', exact: true });
    await expect(pause).toBeVisible();
    await expect.poll(probe.metadata).toBe(title);
    await expect.poll(probe.playing).toBe(1);
    await expect
      .poll(() => page.evaluate(() => navigator.mediaSession.playbackState))
      .toBe('playing');

    // A call pauses the page's elements and resumes them after.
    await page.evaluate(() =>
      (
        window as unknown as { musicProbe: MusicProbe }
      ).musicProbe.elements[0].pause(),
    );
    await expect(play).toBeVisible();
    const held = await musicPosition(page);
    await page.waitForTimeout(400);
    expect(await musicPosition(page)).toBeCloseTo(held, 1);
    await page.evaluate(() =>
      (
        window as unknown as { musicProbe: MusicProbe }
      ).musicProbe.elements[0].play(),
    );
    await expect(pause).toBeVisible();
    await expect.poll(() => musicPosition(page)).toBeGreaterThan(held);

    // The drawer's controls drive the queue; paused, it stays there.
    await probe.action('pause');
    await expect(play).toBeVisible();
    await expect.poll(probe.playing).toBe(0);
    await expect
      .poll(() => page.evaluate(() => navigator.mediaSession.playbackState))
      .toBe('paused');
    await expect.poll(probe.metadata).toBe(title);
    await probe.action('play');
    await expect(pause).toBeVisible();
    await expect.poll(probe.playing).toBe(1);
    await probe.action('seekto', { seekTime: 12 });
    await expect.poll(() => musicPosition(page)).toBeGreaterThanOrEqual(12);
    await probe.action('nexttrack');
    await expect.poll(probe.metadata).toBe('Second track');

    // A finished queue keeps its controls, and plays again from them.
    await probe.action('nexttrack');
    await expect(music.getByRole('status')).toContainText('Queue finished');
    await expect.poll(probe.playing).toBe(0);
    await expect.poll(probe.metadata).toBe('Second track');
    await probe.action('play');
    await expect.poll(probe.metadata).toBe(title);
    await expect(pause).toBeVisible();
    await expect.poll(probe.playing).toBe(1);

    await music
      .getByRole('button', { name: 'Close player', exact: true })
      .click();
    await expect.poll(probe.metadata).toBeNull();
    await expect.poll(probe.playing).toBe(0);
    expect(await probe.read((p) => Object.keys(p.handlers))).toEqual([]);
    expect(state.errors).toEqual([]);
  });
});

test.describe('music on a phone', () => {
  test.use({ hasTouch: true, viewport: { width: 390, height: 844 } });

  test('now playing slides with the animation duration the user chose', async ({
    page,
  }) => {
    await page.addInitScript(() => {
      const moves: { transforms: string[]; duration: number }[] = [];
      Object.assign(window, { sheetMoves: moves });
      const animate = Element.prototype.animate;
      Element.prototype.animate = function (keyframes, options) {
        const frames = keyframes as Keyframe[];
        if (this.tagName === 'DIALOG' && frames[0]?.transform)
          moves.push({
            transforms: frames.map((frame) => String(frame.transform)),
            duration: (options as KeyframeAnimationOptions).duration as number,
          });
        return animate.call(this, keyframes, options);
      };
    });
    await fixture(page, { music: true, gapless: true });
    await page.evaluate(() =>
      (
        globalThis as typeof globalThis & {
          __acceptAppearance: (value: {
            animation_duration_ms: number;
          }) => void;
        }
      ).__acceptAppearance({ animation_duration_ms: 400 }),
    );
    const moves = () =>
      page.evaluate(
        () => (window as unknown as { sheetMoves: unknown[] }).sheetMoves,
      );
    const opener = page.getByRole('button', { name: 'Open now playing' });
    await opener.tap();
    const sheet = page.getByRole('dialog', { name: 'Now playing' });
    await expect(sheet).toBeVisible();
    await expect
      .poll(moves)
      .toEqual([{ transforms: ['translateY(100%)', 'none'], duration: 400 }]);
    await expect
      .poll(() =>
        sheet.evaluate((dialog) => dialog.getBoundingClientRect().top),
      )
      .toBe(0);
    await sheet.getByRole('button', { name: 'Close now playing' }).tap();
    // It stays on screen while it leaves.
    expect(
      await page
        .locator('dialog[aria-label="Now playing"]')
        .evaluate((dialog: HTMLDialogElement) => dialog.open),
    ).toBe(true);
    await expect(sheet).toBeHidden();
    expect((await moves()).at(-1)).toMatchObject({ duration: 400 });
    await expect(opener).toBeFocused();
  });

  test('now playing always fits the screen, whatever the artwork and the queue', async ({
    page,
  }, testInfo) => {
    const state = await fixture(page, {
      music: true,
      gapless: true,
      queue: true,
      artwork: true,
    });
    await page.getByRole('button', { name: 'Open now playing' }).tap();
    const sheet = page.getByRole('dialog', { name: 'Now playing' });
    await expect
      .poll(() =>
        sheet.evaluate((dialog) => dialog.getBoundingClientRect().top),
      )
      .toBe(0);
    const inScreen = async (width: number, height: number) => {
      const { scroll, parts } = await sheet.evaluate((dialog) => ({
        scroll: dialog.scrollHeight - dialog.clientHeight,
        parts: [...dialog.querySelectorAll('button, input, img, h2')].map(
          (part) => ({
            name: part.outerHTML.slice(0, 60),
            ...part.getBoundingClientRect().toJSON(),
          }),
        ),
      }));
      expect(scroll).toBe(0);
      expect(parts.length).toBeGreaterThan(5);
      for (const part of parts) {
        expect(part.left, part.name).toBeGreaterThanOrEqual(0);
        expect(part.top, part.name).toBeGreaterThanOrEqual(0);
        expect(part.right, part.name).toBeLessThanOrEqual(width);
        expect(part.bottom, part.name).toBeLessThanOrEqual(height);
      }
    };
    const art = sheet.locator('img');
    for (const [width, height] of [
      [390, 844],
      [360, 560],
      [320, 480],
      [700, 360],
    ]) {
      await page.setViewportSize({ width, height });
      await expect(art).toBeVisible();
      await inScreen(width, height);
      const box = (await art.boundingBox())!;
      expect(box.width).toBeCloseTo(box.height, 0);
      expect(box.height).toBeGreaterThan(100);
      await testInfo.attach(`now-playing-${width}x${height}`, {
        body: await page.screenshot(),
        contentType: 'image/png',
      });
    }
    await page.setViewportSize({ width: 360, height: 560 });
    // The queue takes the artwork's place instead of growing the page.
    const queue = sheet.getByRole('button', { name: 'Queue', exact: true });
    await queue.tap();
    await expect(queue).toHaveAttribute('aria-pressed', 'true');
    await expect(sheet.getByText('Up next · 1')).toBeVisible();
    await expect(art).toHaveCount(0);
    await expect(
      sheet.getByRole('button', { name: 'Play Second track' }),
    ).toBeVisible();
    await inScreen(360, 560);
    await testInfo.attach('now-playing-queue', {
      body: await page.screenshot(),
      contentType: 'image/png',
    });
    await queue.tap();
    await expect(art).toBeVisible();
    expect(state.errors).toEqual([]);
  });

  test('the favorite button of now playing holds still while music plays', async ({
    page,
  }) => {
    let reads = 0;
    page.on('request', (request) => {
      if (new URL(request.url()).pathname.endsWith('/state')) reads++;
    });
    const state = await fixture(page, { music: true, gapless: true });
    await page.getByRole('button', { name: 'Open now playing' }).tap();
    const favorite = page
      .getByRole('dialog', { name: 'Now playing' })
      .getByRole('button', { name: /Favorites$/ });
    await expect(favorite).toBeEnabled();
    await expect.poll(() => musicPosition(page)).toBeGreaterThan(0.5);
    const changes = await favorite.evaluate(
      (button) =>
        new Promise<number>((resolve) => {
          let count = 0;
          const observer = new MutationObserver((mutations) => {
            count += mutations.length;
          });
          observer.observe(button, { attributes: true, subtree: true });
          setTimeout(() => {
            observer.disconnect();
            resolve(count);
          }, 1000);
        }),
    );
    expect(changes).toBe(0);
    expect(reads).toBe(1);
    expect(state.errors).toEqual([]);
  });
});

test('web playback records active time but excludes paused time and seeking', async ({
  page,
}) => {
  const state = await fixture(page);
  await decoded(page);
  await expect
    .poll(() =>
      page
        .locator('video')
        .evaluate((video: HTMLVideoElement) => video.currentTime),
    )
    .toBeGreaterThan(0.5);
  await page
    .locator('video')
    .evaluate((video: HTMLVideoElement) => video.pause());
  await expect.poll(() => state.progress.at(-1)?.state).toBe('paused');
  const seconds = state.progress.at(-1)!.active_seconds;
  expect(seconds).toBeGreaterThan(0);
  const position = await page
    .locator('video')
    .evaluate((video: HTMLVideoElement) => video.currentTime);
  expect(seconds).toBeLessThanOrEqual(position + 1);
  await page.locator('video').evaluate(async (video: HTMLVideoElement) => {
    await new Promise<void>((resolve) => {
      video.addEventListener('seeked', () => resolve(), { once: true });
      video.currentTime = 45;
    });
  });
  await page.getByRole('button', { name: 'Close player', exact: true }).click();
  await expect.poll(() => state.progress.at(-1)?.state).toBe('stopped');
  expect(state.progress.at(-1)!.active_seconds).toBe(seconds);
  expect(state.progress.at(-1)!.position).toBeGreaterThanOrEqual(45);
  expect(state.errors).toEqual([]);
});

test('failed progress reports keep web playback going until the server refuses the session', async ({
  page,
}) => {
  const state = await fixture(page, { failProgress: 'network' });
  const video = page.locator('video');
  const playing = () =>
    video.evaluate((element: HTMLVideoElement) =>
      element.paused ? -1 : element.currentTime,
    );
  await decoded(page);
  await expect.poll(() => state.progressAttempts).toBeGreaterThan(0);
  const at = await playing();
  await expect.poll(playing).toBeGreaterThan(at + 0.5);
  // A server error is skipped like a dropped connection.
  state.failProgress = 503;
  const attempts = state.progressAttempts;
  await video.evaluate((element: HTMLVideoElement) => element.pause());
  await video.evaluate((element: HTMLVideoElement) => element.play());
  await expect.poll(() => state.progressAttempts).toBeGreaterThan(attempts);
  const resumed = await playing();
  await expect.poll(playing).toBeGreaterThan(resumed + 0.5);
  await expect(page.getByRole('alert')).toHaveCount(0);
  // Later reports still arrive once the server answers again.
  state.failProgress = undefined;
  await video.evaluate((element: HTMLVideoElement) => element.pause());
  await expect.poll(() => state.progress.at(-1)?.state).toBe('paused');
  // A session the server refuses ends playback.
  state.failProgress = 404;
  await video.evaluate((element: HTMLVideoElement) => element.play());
  await expect(page.getByRole('alert')).toContainText(
    'Playback session refused.',
  );
  await expect.poll(playing).toBe(-1);
  expect(state.errors).toEqual([]);
});

for (const resumed of ['returning to the page', 'playing'] as const)
  test(`after the page slept past its session, ${resumed} opens the video again on a new element where it stopped`, async ({
    page,
  }) => {
    await page.clock.install();
    const state = await fixture(page);
    const video = page.locator('video');
    const playing = () =>
      video.evaluate((element: HTMLVideoElement) =>
        element.paused ? -1 : element.currentTime,
      );
    await decoded(page);
    await expect.poll(playing).toBeGreaterThan(1);
    await page.getByRole('button', { name: 'Pause', exact: true }).click();
    await expect.poll(() => state.progress.at(-1)?.state).toBe('paused');
    const stopped = await video.evaluate(
      (element: HTMLVideoElement) => element.currentTime,
    );
    const slept = await video.elementHandle();
    expect(state.starts).toHaveLength(1);
    // A frozen page runs no heartbeat; the server has ended the session since.
    await page.clock.setSystemTime(Date.now() + 5 * 60_000);
    if (resumed === 'playing')
      await page.getByRole('button', { name: 'Play', exact: true }).click();
    else
      await page.evaluate(() =>
        document.dispatchEvent(new Event('visibilitychange')),
      );
    await expect.poll(() => state.starts.length).toBe(2);
    expect(state.starts[1].position).toBeCloseTo(stopped, 0);
    expect(await slept!.evaluate((element) => element.isConnected)).toBe(false);
    await decoded(page);
    if (resumed === 'playing')
      await expect.poll(playing).toBeGreaterThan(stopped);
    else {
      await expect(
        page.getByRole('button', { name: 'Play', exact: true }),
      ).toBeVisible();
      expect(
        await video.evaluate((element: HTMLVideoElement) => element.paused),
      ).toBe(true);
    }
    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(state.errors).toEqual([]);
  });

test('a volume drag saves where it starts and where it stops', async ({
  page,
}) => {
  const state = await fixture(page);
  await decoded(page);
  // One input per frame, as a pointer drag delivers them.
  await page
    .getByRole('slider', { name: 'Playback volume' })
    .evaluate(async (input: HTMLInputElement) => {
      for (let step = 1; step <= 30; step++) {
        input.value = String(step / 50);
        input.dispatchEvent(new Event('input', { bubbles: true }));
        await new Promise(requestAnimationFrame);
      }
    });
  await expect.poll(() => state.savedVolume).toBe(0.6);
  expect(state.volumeSaves).toEqual([0.02, 0.6]);
  expect(state.errors).toEqual([]);
});

test('opening and replacing web playback focuses the player for immediate shortcuts', async ({
  page,
}, info) => {
  const state = await fixture(page, { app: true, hold: true });
  const player = page.getByRole('region', { name: 'Media player' });
  const video = page.locator('video');
  await page
    .getByRole('button', { name: 'Watch Channel 0', exact: true })
    .click();
  await expect(player).toBeFocused();
  await page.keyboard.press('m');
  await expect(video).toHaveJSProperty('muted', true);

  state.metadata.release();
  state.preparation.release();
  state.media.release();
  await decoded(page);
  await page.keyboard.press('Space');
  await expect(video).toHaveJSProperty('paused', true);
  await page.keyboard.press('k');
  await expect(video).toHaveJSProperty('paused', false);

  await page
    .getByRole('button', { name: 'Watch Channel 1', exact: true })
    .click();
  await expect(player).toBeFocused();
  await expect.poll(() => state.starts.length).toBe(2);
  await decoded(page);
  await page.keyboard.press('m');
  await expect(video).toHaveJSProperty('muted', false);
  await page.screenshot({ path: info.outputPath('opened-player-focus.png') });
  expect(state.errors).toEqual([]);
});

test('web player fills the workspace edges and resizes by pointer and keyboard', async ({
  page,
}) => {
  const state = await fixture(page, { app: true, playerHeight: 330 });
  await page
    .getByRole('button', { name: 'Watch Channel 0', exact: true })
    .click();
  await decoded(page);
  const player = page.getByRole('region', { name: 'Media player' });
  const handle = page.getByRole('slider', { name: 'Resize player height' });
  await expect(player).toHaveCSS('transform', 'none');
  const edges = await player.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const workspace = element.closest('.workspace-scroll')!;
    const bounds = workspace.getBoundingClientRect();
    return {
      left: box.left - bounds.left,
      top: box.top - bounds.top,
      right: bounds.left + workspace.clientWidth - box.right,
    };
  });
  expect(Math.abs(edges.left)).toBeLessThanOrEqual(1);
  expect(Math.abs(edges.top)).toBeLessThanOrEqual(1);
  expect(Math.abs(edges.right)).toBeLessThanOrEqual(1);
  const initial = (await player.boundingBox())!.height;
  expect(initial).toBeCloseTo(330, 0);
  const grip = (await handle.boundingBox())!;
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(
    grip.x + grip.width / 2,
    grip.y + grip.height / 2 - 100,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect
    .poll(async () => (await player.boundingBox())!.height)
    .toBeCloseTo(initial - 100, 0);
  await expect.poll(() => state.savedHeight).toBeCloseTo(initial - 100, 0);
  await handle.focus();
  await page.keyboard.press('ArrowDown');
  await expect
    .poll(async () => (await player.boundingBox())!.height)
    .toBeCloseTo(initial - 90, 0);
  await expect.poll(() => state.savedHeight).toBeCloseTo(initial - 90, 0);
  await page.keyboard.press('Home');
  await expect(player).toHaveCSS('height', '210px');
  await expect.poll(() => state.savedHeight).toBe(210);
  await page.keyboard.press('Enter');
  await expect
    .poll(() => player.evaluate((element) => element.style.height))
    .toBe('');
  await expect.poll(() => state.savedHeight).toBeNull();
  expect(state.errors).toEqual([]);
});

test('open web player follows remote per-user height changes', async ({
  page,
}) => {
  const state = await fixture(page, { app: true, playerHeight: 330 });
  await page
    .getByRole('button', { name: 'Watch Channel 0', exact: true })
    .click();
  await decoded(page);
  const player = page.getByRole('region', { name: 'Media player' });
  await expect
    .poll(async () => (await player.boundingBox())!.height)
    .toBeCloseTo(330, 0);
  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & {
        __acceptAppearance: (value: { player_height: number | null }) => void;
      }
    ).__acceptAppearance({ player_height: 280 });
  });
  await expect
    .poll(async () => (await player.boundingBox())!.height)
    .toBeCloseTo(280, 0);
  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & {
        __acceptAppearance: (value: { player_height: number | null }) => void;
      }
    ).__acceptAppearance({ player_height: null });
  });
  await expect
    .poll(() => player.evaluate((element) => element.style.height))
    .toBe('');
  expect(state.errors).toEqual([]);
});

test('saved height does not resize fixed player instances', async ({
  page,
}) => {
  const state = await fixture(page, { playerHeight: 330 });
  await decoded(page);
  const player = page.getByRole('region', { name: 'Media player' });
  await expect
    .poll(() => player.evaluate((element) => element.style.height))
    .toBe('');
  await expect(
    page.getByRole('slider', { name: 'Resize player height' }),
  ).toHaveCount(0);
  expect(state.savedHeight).toBe(330);
  expect(state.errors).toEqual([]);
});

async function insidePlayer(page: Page) {
  for (const locator of [
    page.getByRole('heading', { name: title }),
    page.locator('.control-row'),
    page.getByRole('button', { name: 'Quality', exact: true }),
    page.getByRole('button', { name: 'Audio', exact: true }),
    page.getByRole('button', { name: 'Subtitles', exact: true }),
    page.getByRole('button', { name: 'Close player' }),
  ]) {
    const { player, box } = await locator.evaluate((element) => ({
      player: element.closest('.player')!.getBoundingClientRect().toJSON(),
      box: element.getBoundingClientRect().toJSON(),
    }));
    expect(box.x).toBeGreaterThanOrEqual(player.x);
    expect(box.y).toBeGreaterThanOrEqual(player.y);
    expect(box.x + box.width).toBeLessThanOrEqual(player.x + player.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(
      player.y + player.height + 1,
    );
  }
}

test('player appears before preparation and stays loading until video frames arrive', async ({
  page,
}) => {
  const state = await fixture(page, { hold: true });
  const player = page.getByRole('region', { name: 'Media player' });
  await expect(player).toBeVisible();
  await expect(page.locator('video')).toBeVisible();
  await expect(page.getByRole('heading', { name: title })).toBeVisible();
  await expect(page.getByRole('status')).toContainText('Preparing playback');
  const before = (await player.boundingBox())!;
  await insidePlayer(page);
  await page.screenshot({ path: '.local/player-ui/loading.png' });
  state.metadata.release();
  await expect.poll(() => state.starts.length).toBe(1);
  await expect(page.getByRole('status')).toBeVisible();
  state.preparation.release();
  await expect(page.getByRole('status')).toContainText('Buffering');
  expect(
    await page.locator('video').evaluate((v: HTMLVideoElement) => v.readyState),
  ).toBe(0);
  state.media.release();
  await decoded(page);
  expect((await player.boundingBox())!.height).toBeCloseTo(before.height, 0);
  await page.locator('video').dispatchEvent('waiting');
  await expect(page.getByRole('status')).toContainText('Buffering');
  await page.locator('video').dispatchEvent('playing');
  await expect(page.getByRole('status')).toHaveCount(0);
  expect(state.errors).toEqual([]);
});

test('controls hide, recover with keyboard, retain volume, seek, and stay inside fullscreen and mobile video', async ({
  page,
}) => {
  const state = await fixture(page);
  await decoded(page);
  await page.mouse.move(1, 1);
  await expect(page.locator('.player-controls')).toHaveCSS('opacity', '0', {
    timeout: 5000,
  });
  await page.keyboard.press('Tab');
  await expect(
    page.getByRole('button', { name: 'Close player' }),
  ).toBeFocused();
  await expect(page.locator('.player-controls')).toHaveCSS('opacity', '1');
  // A press on the video while a menu is open only closes the menu.
  await page.getByRole('button', { name: 'Audio', exact: true }).click();
  await expect(page.getByRole('menu', { name: 'Audio' })).toBeVisible();
  await page.locator('video').click({ force: true });
  await expect(page.getByRole('menu')).toHaveCount(0);
  expect(
    await page.locator('video').evaluate((v: HTMLVideoElement) => v.paused),
  ).toBe(false);
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  const volume = page.getByRole('slider', { name: 'Playback volume' });
  await volume.fill('0.23');
  await expect.poll(() => state.savedVolume).toBe(0.23);
  await page.getByRole('button', { name: 'Mute', exact: true }).click();
  expect(
    await page.locator('video').evaluate((v: HTMLVideoElement) => v.muted),
  ).toBe(true);
  await page.getByRole('button', { name: 'Unmute', exact: true }).click();
  await expect(volume).toHaveValue('0.23');
  await page.getByRole('slider', { name: 'Playback position' }).fill('8');
  await expect
    .poll(() =>
      page.locator('video').evaluate((v: HTMLVideoElement) => v.currentTime),
    )
    .toBeCloseTo(8, 0);
  expect(state.seeks).toEqual([]);
  await page.getByRole('button', { name: 'Fullscreen', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        document.fullscreenElement?.classList.contains('player'),
      ),
    )
    .toBe(true);
  await insidePlayer(page);
  await page.screenshot({ path: '.local/player-ui/fullscreen.png' });
  await page.getByRole('button', { name: 'Exit fullscreen' }).click();
  await page.getByRole('button', { name: 'Quality', exact: true }).click();
  await expect(page.getByRole('menu', { name: 'Quality' })).toBeVisible();
  await page
    .getByRole('menuitemradio', { name: 'Original (540p)', exact: true })
    .click();
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].options.quality).toBe('original');
  expect(state.starts[1].position).toBeGreaterThanOrEqual(8);
  await decoded(page);
  await expect(volume).toHaveValue('0.23');
  await page.getByRole('button', { name: 'Quality', exact: true }).click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Original (540p)', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page.screenshot({ path: '.local/player-ui/settings.png' });
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await page.getByRole('button', { name: 'Audio', exact: true }).click();
  await expect(page.getByRole('menu', { name: 'Audio' })).toBeVisible();
  await expect(
    page.getByRole('menuitemradio', { name: 'Default', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page.getByRole('button', { name: 'Subtitles', exact: true }).click();
  await expect(page.getByRole('menu', { name: 'Audio' })).toHaveCount(0);
  await expect(
    page.getByRole('menuitemradio', { name: 'Off', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  await expect(
    page.getByRole('group', { name: 'Playback settings' }),
  ).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.locator('.primary-sidebar')).toBeHidden();
  const playerWidth = (await page.locator('.player').boundingBox())!.width;
  const outsidePlayer = page.viewportSize()!.width - playerWidth;
  await page.setViewportSize({ width: outsidePlayer + 380, height: 844 });
  await expect(page.locator('.player-volume-range')).toBeHidden();
  await expect(page.locator('.playback-mode')).toBeHidden();
  await page.setViewportSize({ width: outsidePlayer + 381, height: 844 });
  // Narrow windows with a mouse keep the player volume; only touch devices hide it.
  await expect(page.locator('.player-volume-range')).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await insidePlayer(page);
  // Changing quality preserves the pause established before seeking.
  await expect(
    page.getByRole('button', { name: 'Play', exact: true }),
  ).toBeVisible();
  await page.screenshot({ path: '.local/player-ui/mobile.png' });
  expect(state.errors).toEqual([]);
});

test('fullscreen shortcut exits while the entry event is still pending', async ({
  page,
}, testInfo) => {
  await fixture(page);
  await decoded(page);
  await page.evaluate(() => {
    document.addEventListener(
      'fullscreenchange',
      (event) => {
        if (document.fullscreenElement) event.stopImmediatePropagation();
      },
      { capture: true },
    );
  });
  await page.getByRole('region', { name: 'Media player' }).focus();
  await page.keyboard.press('f');
  await expect
    .poll(() => page.evaluate(() => document.fullscreenElement !== null))
    .toBe(true);
  await page.keyboard.press('f');
  await expect
    .poll(() => page.evaluate(() => document.fullscreenElement === null))
    .toBe(true);
  await testInfo.attach('fullscreen-shortcut', {
    body: await page.screenshot(),
    contentType: 'image/png',
  });
});

for (const paused of [false, true]) {
  test(`right-click allows the browser menu and double-click toggles fullscreen while playback stays ${paused ? 'paused' : 'playing'}`, async ({
    page,
  }) => {
    await page.clock.install();
    await fixture(page);
    await decoded(page);
    const video = page.locator('video');
    const point = { x: 100, y: 100 };
    const player = page.getByRole('region', { name: 'Media player' });
    if (paused)
      await player.getByRole('button', { name: 'Pause', exact: true }).click();
    await expect(video).toHaveJSProperty('paused', paused);
    await video.evaluate((element) => {
      document.addEventListener(
        'contextmenu',
        (event) => {
          element.dataset.contextMenu = event.defaultPrevented
            ? 'blocked'
            : 'allowed';
        },
        { once: true },
      );
      // Catch transient playback changes even if the second click undoes them.
      element.addEventListener(
        element.paused ? 'play' : 'pause',
        () => {
          element.dataset.playbackChanged = 'true';
        },
        { once: true },
      );
    });
    await video.click({ button: 'right', position: point });
    await expect(video).toHaveAttribute('data-context-menu', 'allowed');
    for (const fullscreen of [true, false]) {
      await video.dblclick({ position: point });
      await expect
        .poll(() =>
          player.evaluate((element) => document.fullscreenElement === element),
        )
        .toBe(fullscreen);
    }
    await page.clock.runFor(500);
    await expect(video).toHaveJSProperty('paused', paused);
    expect(await video.getAttribute('data-playback-changed')).toBeNull();
  });
}

test('web player supports YouTube playback shortcuts and single-click play and pause', async ({
  page,
}, info) => {
  const state = await fixture(page, { subtitles: true });
  await decoded(page);
  const player = page.getByRole('region', { name: 'Media player' });
  const video = page.locator('video');

  // A mouse reveals the controls by hovering, so its click still pauses after
  // they hide instead of only revealing them like a tap.
  await video.hover({ position: { x: 100, y: 100 } });
  await expect(page.locator('.player-controls')).toHaveCSS('opacity', '0', {
    timeout: 5000,
  });
  await page.mouse.down();
  await page.mouse.up();
  await expect(player).toBeFocused();
  await expect
    .poll(() => video.evaluate((element) => element.paused))
    .toBe(true);
  // Only touch shows the larger Play/Pause button over the picture.
  await expect(page.locator('.center-playback')).toHaveCount(0);
  await video.click({ position: { x: 100, y: 100 } });
  await expect
    .poll(() => video.evaluate((element) => element.paused))
    .toBe(false);

  await page.keyboard.press('k');
  await expect
    .poll(() => video.evaluate((element) => element.paused))
    .toBe(true);
  await page.keyboard.press('Space');
  await expect
    .poll(() => video.evaluate((element) => element.paused))
    .toBe(false);
  await page.keyboard.press('k');
  await expect(video).toHaveJSProperty('paused', true);

  await video.evaluate((element) => {
    element.currentTime = 20;
  });
  // The player only follows the video once it can show the sought frame.
  await expect(
    page.getByRole('slider', { name: 'Playback position' }),
  ).toHaveValue('20');
  await player.focus();
  for (const [key, expected] of [
    ['ArrowLeft', 15],
    ['ArrowRight', 20],
    ['j', 10],
    ['l', 20],
  ] as const) {
    await page.keyboard.press(key);
    await expect
      .poll(() => video.evaluate((element) => element.currentTime))
      .toBeCloseTo(expected, 1);
  }

  await page.keyboard.press('ArrowUp');
  await expect
    .poll(() => video.evaluate((element) => element.volume))
    .toBeCloseTo(0.36, 2);
  await page.keyboard.press('ArrowDown');
  await expect
    .poll(() => video.evaluate((element) => element.volume))
    .toBeCloseTo(0.31, 2);
  await page.keyboard.press('m');
  expect(await video.evaluate((element) => element.muted)).toBe(true);
  await expect(player).toBeFocused();
  await expect(player).not.toHaveCSS('outline-style', 'none');

  await page.keyboard.press('f');
  await expect
    .poll(() =>
      page.evaluate(() =>
        document.fullscreenElement?.classList.contains('player'),
      ),
    )
    .toBe(true);
  await expect(player).toBeFocused();
  await expect(player).toHaveCSS('outline-style', 'none');
  await page.keyboard.press('m');
  expect(await video.evaluate((element) => element.muted)).toBe(false);
  await expect(player).toHaveCSS('outline-style', 'none');
  await page.screenshot({ path: info.outputPath('fullscreen-keyboard.png') });
  await page.keyboard.press('f');
  await expect
    .poll(() => page.evaluate(() => document.fullscreenElement))
    .toBeNull();
  await expect(player).toBeFocused();
  await expect(player).not.toHaveCSS('outline-style', 'none');

  await expect
    .poll(() => video.evaluate((element) => element.textTracks.length))
    .toBe(1);
  await page.keyboard.press('c');
  await expect
    .poll(() => video.evaluate((element) => element.textTracks[0]?.mode))
    .toBe('showing');
  await page.keyboard.press('c');
  await expect
    .poll(() => video.evaluate((element) => element.textTracks[0]?.mode))
    .toBe('disabled');

  const beforeStep = await video.evaluate((element) => element.currentTime);
  await page.keyboard.press('.');
  await expect
    .poll(() => video.evaluate((element) => element.currentTime))
    .toBeCloseTo(beforeStep + 1 / 12, 2);
  await page.keyboard.press(',');
  await expect
    .poll(() => video.evaluate((element) => element.currentTime))
    .toBeCloseTo(beforeStep, 2);

  await page.keyboard.press('Shift+Period');
  expect(await video.evaluate((element) => element.playbackRate)).toBe(1.25);
  await page.keyboard.press('Shift+Comma');
  expect(await video.evaluate((element) => element.playbackRate)).toBe(1);
  expect(state.errors).toEqual([]);
});

/** The grayscale pixels of the video area, subtitles and controls included. */
async function videoPixels(page: Page) {
  const video = page.locator('video');
  const data = execFileSync(
    'ffmpeg',
    [
      ...['-hide_banner', '-loglevel', 'error', '-i', 'pipe:0'],
      ...['-f', 'rawvideo', '-pix_fmt', 'gray', 'pipe:1'],
    ],
    {
      input: await video.screenshot(),
      windowsHide: true,
      maxBuffer: 32 * 1024 * 1024,
    },
  );
  return { data, width: Math.round((await video.boundingBox())!.width) };
}
/**
 * The width of what was drawn over `from` inside the player's header,
 * controls and focus outline: subtitle text grows with its size.
 */
function drawnWidth(
  from: Awaited<ReturnType<typeof videoPixels>>,
  to: Awaited<ReturnType<typeof videoPixels>>,
) {
  let left = Infinity,
    right = -Infinity;
  const { width } = from;
  const height = from.data.length / width;
  for (let y = Math.round(height * 0.2); y < height * 0.8; y++)
    for (let x = 8; x < width - 8; x++)
      if (Math.abs(from.data[y * width + x] - to.data[y * width + x]) > 64) {
        left = Math.min(left, x);
        right = Math.max(right, x);
      }
  return Math.max(0, right - left);
}

test('styled subtitles load their renderer when shown, both renderers follow the offset and size, and picture subtitles transcode the video', async ({
  page,
}, info) => {
  const requests: string[] = [];
  page.on('request', (request) => requests.push(request.url()));
  const state = await fixture(page, { styled: true });
  await decoded(page);
  // The renderer stays unready until the video pauses, so it sees no new frame.
  const font = responseGate();
  await page.route('**/fixture/font?*', async (route) => {
    await font.promise;
    await route.fallback();
  });
  const player = page.getByRole('region', { name: 'Media player' });
  const video = page.locator('video');
  // The server chooses forced subtitles until the user picks some, and can
  // burn picture ones in.
  expect(state.starts[0].options).toMatchObject({
    subtitle: null,
    capabilities: { burn_subtitles: true },
  });
  const choose = async (name: string) => {
    await page.getByRole('button', { name: 'Subtitles', exact: true }).click();
    await page.getByRole('menuitemradio', { name, exact: true }).click();
    await player.focus();
  };
  const step = async (name: string, times: number) => {
    await page.getByRole('button', { name: 'Subtitles', exact: true }).click();
    for (let i = 0; i < times; i++)
      await page.getByRole('menuitem', { name, exact: true }).click();
    await page.keyboard.press('Escape');
    await player.focus();
  };
  const pauseAt = (time: number) =>
    video.evaluate(async (element: HTMLVideoElement, time) => {
      element.pause();
      const seeked = new Promise((resolve) =>
        element.addEventListener('seeked', resolve, { once: true }),
      );
      element.currentTime = time;
      await seeked;
    }, time);
  const styledRenderer = () =>
    requests.filter((url) => /jassub|styled-subtitles/.test(url));
  expect(styledRenderer()).toEqual([]);
  // Turning subtitles on prefers a text track to one that needs a transcode.
  await player.focus();
  await page.keyboard.press('c');
  await expect
    .poll(() =>
      video.evaluate(
        (element: HTMLVideoElement) =>
          [...element.textTracks].find((track) => track.id === 'english')?.mode,
      ),
    )
    .toBe('showing');
  expect(state.starts).toHaveLength(1);

  await choose('en Signs');
  await expect(page.locator('canvas.styled-subtitles')).toHaveCount(1);
  await expect.poll(() => styledRenderer().length).toBeGreaterThan(0);
  await expect
    .poll(() => requests.some((url) => url.includes('/fixture/font')))
    .toBe(true);
  // The sign shows during the first second, so only an offset shows it at 2 s.
  await pauseAt(2);
  font.release();
  await expect(page.locator('.player-controls')).toHaveCSS('opacity', '1');
  const none = await videoPixels(page);
  for (let i = 0; i < 15; i++) await page.keyboard.press('x');
  let sign = 0;
  await expect
    .poll(async () => (sign = drawnWidth(none, await videoPixels(page))))
    .toBeGreaterThan(100);
  await page.screenshot({ path: info.outputPath('styled-subtitles.png') });
  await step('Larger subtitles', 5);
  await expect
    .poll(async () => drawnWidth(none, await videoPixels(page)))
    .toBeGreaterThan(sign * 1.35);
  await page.screenshot({ path: info.outputPath('styled-larger.png') });
  await page.getByRole('button', { name: 'Subtitles', exact: true }).click();
  await expect(
    page.getByRole('group', { name: 'Offset' }).getByText('+1.5 s'),
  ).toBeVisible();
  await page.screenshot({ path: info.outputPath('subtitle-menu.png') });
  await page.keyboard.press('Escape');
  await player.focus();
  await expect
    .poll(() => state.preferenceSaves.at(-1)?.subtitle_size)
    .toBe(1.5);

  // WebVTT keeps the playback's offset and size.
  await choose('en English');
  await expect(page.locator('canvas.styled-subtitles')).toHaveCount(0);
  const cueStart = () =>
    video.evaluate(
      (element: HTMLVideoElement) =>
        [...element.textTracks].find((track) => track.id === 'english')
          ?.cues?.[0]?.startTime,
    );
  await expect.poll(cueStart).toBeCloseTo(1.5, 5);
  await page.keyboard.press('z');
  await expect.poll(cueStart).toBeCloseTo(1.4, 5);
  let larger = 0;
  await expect
    .poll(async () => (larger = drawnWidth(none, await videoPixels(page))))
    .toBeGreaterThan(100);
  await page.screenshot({ path: info.outputPath('webvtt-larger.png') });
  await step('Smaller subtitles', 5);
  await expect
    .poll(async () => drawnWidth(none, await videoPixels(page)))
    .toBeLessThan(larger / 1.35);
  await page.screenshot({ path: info.outputPath('webvtt.png') });

  // A picture subtitle starts a transcode that burns it in, and leaving it
  // starts one without.
  await choose('en DVD (Forced)');
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].options.subtitle).toBe('embedded-3');
  await expect(page.locator('.playback-mode')).toHaveAttribute(
    'title',
    'Picture subtitles are burned into the video',
  );
  await page.getByRole('button', { name: 'Subtitles', exact: true }).click();
  await expect(
    page.getByRole('menuitemradio', { name: 'en DVD (Forced)' }),
  ).toHaveAttribute('aria-checked', 'true');
  await expect(
    page.getByRole('menuitem', { name: 'Show subtitles later' }),
  ).toHaveCount(0);
  await page.keyboard.press('Escape');
  await choose('Off');
  await expect.poll(() => state.starts.length).toBe(3);
  expect(state.starts[2].options.subtitle).toBe('off');
  expect(state.errors).toEqual([]);
});

test.describe('touch video playback', () => {
  test.use({ hasTouch: true, viewport: { width: 390, height: 844 } });

  test('repeated side taps accumulate during a slow transcoded seek and keep paused playback paused', async ({
    page,
  }, testInfo) => {
    await page.clock.install();
    const state = await fixture(page, { mode: 'remux' });
    await decoded(page);
    const video = page.locator('video');
    await page.getByRole('button', { name: 'Pause', exact: true }).tap();
    const position = page.getByRole('slider', { name: 'Playback position' });
    await position.fill('20');
    await expect
      .poll(async () => Number(await position.inputValue()))
      .toBeCloseTo(20, 0);
    await expect
      .poll(() =>
        video.evaluate((element: HTMLVideoElement) => element.readyState),
      )
      .toBeGreaterThanOrEqual(2);
    await page.route('**/api/v1/playback/*/seek', async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 500));
      await route.fallback();
    });
    await freezeClock(page);
    for (let tap = 0; tap < 3; tap++) {
      await video.tap({ position: { x: 340, y: 95 } });
    }
    await page.clock.resume();
    await expect
      .poll(async () => Number(await position.inputValue()))
      .toBeCloseTo(40, 0);
    await expect
      .poll(() =>
        video.evaluate((element: HTMLVideoElement) => element.readyState),
      )
      .toBeGreaterThanOrEqual(2);
    await expect(video).toHaveJSProperty('paused', true);
    await page.screenshot({
      path: testInfo.outputPath('mobile-transcoded-seek.png'),
    });
    expect(state.errors).toEqual([]);
  });

  test('surface taps toggle controls and only the play buttons toggle touch playback', async ({
    page,
  }, testInfo) => {
    const state = await fixture(page);
    await decoded(page);
    const video = page.locator('video');
    const controls = page.locator('.player-controls');

    await expect(controls).toHaveCSS('opacity', '0', { timeout: 5000 });
    await video.tap({ position: { x: 195, y: 100 } });
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(video).toHaveJSProperty('paused', false);
    // The centered Play/Pause button covers the middle while controls show.
    await video.tap({ position: { x: 250, y: 100 } });
    await expect(controls).toHaveCSS('opacity', '0');
    await expect(video).toHaveJSProperty('paused', false);

    // A tap where the hidden Pause button sits must only reveal it.
    const pause = page.getByRole('button', { name: 'Pause', exact: true });
    const box = (await pause.boundingBox())!;
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(video).toHaveJSProperty('paused', false);
    await pause.tap();
    await expect(video).toHaveJSProperty('paused', true);
    await page.locator('.player-header h2').tap();
    await expect(controls).toHaveCSS('opacity', '0');
    await video.tap({ position: { x: 195, y: 100 } });
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(video).toHaveJSProperty('paused', true);
    await testInfo.attach('Paused touch video', {
      body: await page.screenshot({
        path: testInfo.outputPath('tap-paused.png'),
      }),
      contentType: 'image/png',
    });
    await page.getByRole('button', { name: 'Play', exact: true }).tap();
    await expect(video).toHaveJSProperty('paused', false);
    await expect(page.locator('.volume-controls')).toHaveCount(0);
    await expect(video).toHaveJSProperty('volume', 1);
    await expect(video).toHaveJSProperty('muted', false);
    await expect(video).toHaveJSProperty('paused', false);
    // Mobile browsers leave :hover on the controls after tapping one.
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('DOM.enable');
    await cdp.send('CSS.enable');
    const { root } = await cdp.send('DOM.getDocument');
    const { nodeId } = await cdp.send('DOM.querySelector', {
      nodeId: root.nodeId,
      selector: '.player-controls',
    });
    await cdp.send('CSS.forcePseudoState', {
      nodeId,
      forcedPseudoClasses: ['hover'],
    });
    await expect(page.locator('.player-controls:hover')).toHaveCount(1);
    await expect(controls).toHaveCSS('opacity', '0', { timeout: 5000 });
    // A tap where the hidden center button sits only reveals the controls.
    await video.tap({ position: { x: 195, y: 100 } });
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(video).toHaveJSProperty('paused', false);

    const center = page.locator('.center-playback');
    await expect(center).toHaveCSS('opacity', '1');
    const centerBox = (await center.boundingBox())!;
    const videoBox = (await video.boundingBox())!;
    expect(centerBox.width).toBeGreaterThanOrEqual(64);
    expect(centerBox.x + centerBox.width / 2).toBeCloseTo(
      videoBox.x + videoBox.width / 2,
      0,
    );
    await center.tap();
    await expect(video).toHaveJSProperty('paused', true);
    await expect(
      page.getByRole('button', { name: 'Play', exact: true }),
    ).toBeVisible();
    await expect(center).toHaveCSS('opacity', '1');
    await center.tap();
    await expect(video).toHaveJSProperty('paused', false);
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(controls).toHaveCSS('opacity', '0', { timeout: 5000 });
    await expect(center).toHaveCSS('opacity', '0');
    await expect(center).toHaveCSS('pointer-events', 'none');
    expect(state.errors).toEqual([]);
  });

  test('the center play button fits between the header and controls of a short picture', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 320, height: 640 });
    const state = await fixture(page);
    await decoded(page);
    const video = page.locator('video');
    const controls = page.locator('.player-controls');
    const center = page.locator('.center-playback');
    await expect(controls).toHaveCSS('opacity', '0', { timeout: 5000 });
    await video.tap({ position: { x: 20, y: 20 } });
    await expect(center).toHaveCSS('opacity', '1');

    const box = (await center.boundingBox())!;
    const close = (await page
      .getByRole('button', { name: 'Close player' })
      .boundingBox())!;
    const seek = (await page
      .getByRole('slider', { name: 'Playback position' })
      .boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(40);
    expect(box.y).toBeGreaterThanOrEqual(close.y + close.height);
    expect(box.y + box.height).toBeLessThanOrEqual(seek.y);
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(video).toHaveJSProperty('paused', true);
    await expect(controls).toHaveCSS('opacity', '1');
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(video).toHaveJSProperty('paused', false);

    // An open menu keeps the button shown beneath its backdrop, which takes
    // the tap and closes the menu.
    await page.getByRole('button', { name: 'Quality', exact: true }).tap();
    await expect(page.getByRole('menu', { name: 'Quality' })).toBeVisible();
    await expect(center).toHaveCSS('opacity', '1');
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
    await expect(page.getByRole('menu', { name: 'Quality' })).toHaveCount(0);
    await expect(video).toHaveJSProperty('paused', false);

    // A picture wider than 16:9 letterboxes so the button still fits.
    const player = page.getByRole('region', { name: 'Media player' });
    await video.evaluate((element: HTMLVideoElement) => {
      Object.defineProperty(element, 'videoWidth', { value: 2400 });
      Object.defineProperty(element, 'videoHeight', { value: 1000 });
      element.dispatchEvent(new Event('resize'));
    });
    await expect
      .poll(async () => {
        const { width, height } = (await player.boundingBox())!;
        return height / width;
      })
      .toBeCloseTo(9 / 16, 2);
    await video.tap({ position: { x: 20, y: 20 } });
    await expect(center).toHaveCSS('opacity', '1');
    const wide = (await center.boundingBox())!;
    expect(wide.height).toBeGreaterThanOrEqual(40);
    await page.touchscreen.tap(
      wide.x + wide.width / 2,
      wide.y + wide.height / 2,
    );
    await expect(video).toHaveJSProperty('paused', true);
    expect(state.errors).toEqual([]);
  });
});

test('online originals play as byte-range HLS and seek within the client', async ({
  page,
}) => {
  const state = await fixture(page, { indexed: true });
  await decoded(page);
  expect(state.ranges.some((range) => range.startsWith('audio:'))).toBe(true);
  const position = page.getByRole('slider', { name: 'Playback position' });
  await position.fill('42');
  await expect
    .poll(async () => Number(await position.inputValue()))
    .toBeGreaterThanOrEqual(42);
  await decoded(page);
  // Only the fragment containing the target is requested; the server never restarts.
  let start = 0;
  const target = fragmentIndex(original.video).fragments.find((fragment) => {
    start += fragment.duration;
    return start > 42;
  })!;
  expect(state.ranges).toContain(`video:${target.offset}`);
  expect(state.seeks).toEqual([]);
  expect(state.starts).toHaveLength(1);
  expect(state.errors).toEqual([]);
});

test('a seek near the end of an unbuffered fragment waits for the next one before resuming', async ({
  page,
}) => {
  const state = await fixture(page, { indexed: true, hold: true });
  const { fragments } = fragmentIndex(original.video);
  // Two-second fragments: the target is 0.5 s before the end of the one at 40 s.
  const starts = fragments.map((_, index) =>
    fragments.slice(0, index).reduce((sum, f) => sum + f.duration, 0),
  );
  const target = fragments.findIndex((_, index) => starts[index] >= 40);
  const seekTo = starts[target + 1] - 0.5;
  // Initial buffering stops at 20 s; only the target fragment is delivered.
  state.held.test = (track, offset) =>
    track === 'video' &&
    offset >= fragments[10].offset &&
    offset !== fragments[target].offset;
  state.metadata.release();
  state.preparation.release();
  state.media.release();
  await decoded(page);
  const video = page.locator('video');
  await page
    .getByRole('slider', { name: 'Playback position' })
    .fill(String(seekTo));
  await expect
    .poll(() =>
      video.evaluate(
        (v: HTMLVideoElement, at) =>
          Array.from({ length: v.buffered.length }).some(
            (_, i) => v.buffered.start(i) <= at && at < v.buffered.end(i),
          ),
        seekTo,
      ),
    )
    .toBe(true);
  // With half a second buffered, playback waits instead of starting and stalling.
  await page.waitForTimeout(1500);
  expect(
    await video.evaluate((v: HTMLVideoElement) => v.currentTime),
  ).toBeCloseTo(seekTo, 1);
  await expect(page.getByRole('status')).toContainText('Buffering');
  await expect(
    page.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  state.held.release();
  await expect
    .poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThan(seekTo + 1);
  await expect(page.getByRole('status')).toHaveCount(0);
  expect(state.seeks).toEqual([]);
  expect(state.errors).toEqual([]);
});

test('pausing while a seek waits for media keeps playback paused', async ({
  page,
}) => {
  const state = await fixture(page, { indexed: true, hold: true });
  const { fragments } = fragmentIndex(original.video);
  state.held.test = (track, offset) =>
    track === 'video' && offset >= fragments[10].offset;
  state.metadata.release();
  state.preparation.release();
  state.media.release();
  await decoded(page);
  await page.getByRole('slider', { name: 'Playback position' }).fill('45');
  await expect(page.getByRole('status')).toContainText('Buffering');
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  await expect(
    page.getByRole('button', { name: 'Play', exact: true }),
  ).toBeVisible();
  state.held.release();
  await expect(page.getByRole('status')).toHaveCount(0);
  await page.waitForTimeout(500);
  const video = page.locator('video');
  await expect(video).toHaveJSProperty('paused', true);
  expect(
    await video.evaluate((v: HTMLVideoElement) => v.currentTime),
  ).toBeCloseTo(45, 0);
  expect(state.errors).toEqual([]);
});

for (const touch of [false, true])
  test.describe(touch ? 'touch seeking' : 'pointer seeking', () => {
    if (touch)
      test.use({
        hasTouch: true,
        isMobile: true,
        viewport: { width: 390, height: 844 },
      });

    test('the seek bar previews and keeps a held position while playback continues and seeks there on release', async ({
      page,
    }) => {
      const state = await fixture(page, { indexed: true, trickplay: true });
      await decoded(page);
      const video = page.locator('video');
      const slider = page.getByRole('slider', { name: 'Playback position' });
      const preview = page.locator('.seek-preview');
      const box = (await slider.boundingBox())!;
      const at = { x: box.x + box.width * 0.75, y: box.y + box.height / 2 };
      // The thumbnail of a time and its label.
      const shows = async (seconds: number) => {
        await expect(preview).toHaveText(
          `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, '0')}`,
        );
        const [x, y] = await preview
          .locator('.seek-preview-image')
          .evaluate((image) =>
            getComputedStyle(image)
              .backgroundPosition.split(' ')
              .map(parseFloat),
          );
        expect(x).toBeCloseTo((Math.floor(seconds / 10) / 9) * 100, 2);
        expect(y).toBe(0);
      };
      const cdp = touch ? await page.context().newCDPSession(page) : null;
      // A touch drags there from the bar's first quarter.
      const press = async (x: number) => {
        if (!cdp) return page.mouse.down();
        await cdp.send('Input.dispatchTouchEvent', {
          type: 'touchStart',
          touchPoints: [{ x: x - box.width * 0.5, y: at.y }],
        });
        for (let step = 1; step <= 5; step++)
          await cdp.send('Input.dispatchTouchEvent', {
            type: 'touchMove',
            touchPoints: [{ x: x - box.width * 0.5 * (1 - step / 5), y: at.y }],
          });
      };
      const release = () =>
        cdp
          ? cdp.send('Input.dispatchTouchEvent', {
              type: 'touchEnd',
              touchPoints: [],
            })
          : page.mouse.up();
      if (touch) {
        // Touch has no hover: a tap brings back the controls playback hid.
        const controls = page.locator('.player-controls');
        await expect(controls).toHaveCSS('opacity', '0', { timeout: 5000 });
        await video.tap();
        await expect(controls).toHaveCSS('opacity', '1');
      } else {
        // Hovering reveals the controls and previews the time under the pointer.
        await slider.hover({
          position: { x: box.width * 0.75, y: box.height / 2 },
        });
        await expect(preview).toBeVisible();
      }
      const hovered = touch ? null : await preview.textContent();
      await press(at.x);
      await expect
        .poll(async () => Number(await slider.inputValue()))
        .toBeGreaterThan(42);
      const held = Number(await slider.inputValue());
      await shows(held);
      if (hovered) expect(hovered).toBe(await preview.textContent());
      // Playback keeps updating its position while the bar stays held.
      const before = await video.evaluate(
        (v: HTMLVideoElement) => v.currentTime,
      );
      await expect
        .poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime))
        .toBeGreaterThan(before + 0.75);
      expect(Number(await slider.inputValue())).toBe(held);
      await shows(held);
      await release();
      await expect
        .poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime))
        .toBeGreaterThanOrEqual(held);
      if (!touch) await page.mouse.move(at.x, box.y - 120);
      await expect(preview).toHaveCount(0);
      await decoded(page);
      expect(state.sheets).toBeGreaterThan(0);
      expect(state.seeks).toEqual([]);
      expect(state.errors).toEqual([]);
    });
  });

test('a seek before playback starts keeps the pause control while it waits', async ({
  page,
}) => {
  const state = await fixture(page, { indexed: true, hold: true });
  state.held.test = (track) => track === 'video';
  state.metadata.release();
  state.preparation.release();
  state.media.release();
  const video = page.locator('video');
  const slider = page.getByRole('slider', { name: 'Playback position' });
  await expect(slider).toBeEnabled();
  // Autoplay has been requested but has no media yet.
  await expect(video).toHaveJSProperty('paused', false);
  await slider.fill('45');
  await expect(page.getByRole('status')).toContainText('Buffering');
  await page.waitForTimeout(500);
  await expect(
    page.getByRole('button', { name: 'Pause', exact: true }),
  ).toBeVisible();
  state.held.release();
  await expect
    .poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThan(45.5);
  await expect(page.getByRole('status')).toHaveCount(0);
  expect(state.errors).toEqual([]);
});

test('transcoded seeking uses the server timeline and live playback omits seeking', async ({
  page,
}) => {
  const state = await fixture(page, { mode: 'remux' });
  await decoded(page);
  await page.getByRole('slider', { name: 'Playback position' }).fill('42');
  await expect.poll(() => state.seeks).toEqual([42]);
  await decoded(page);
  await expect
    .poll(async () =>
      Number(
        await page
          .getByRole('slider', { name: 'Playback position' })
          .inputValue(),
      ),
    )
    .toBeGreaterThanOrEqual(42);
  await page.getByRole('button', { name: 'Close player' }).click();
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  const live = await fixture(page, { live: true, mode: 'remux' });
  await decoded(page);
  await expect(
    page.getByRole('slider', { name: 'Playback position' }),
  ).toHaveCount(0);
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  await page.getByRole('button', { name: 'Play', exact: true }).click();
  await expect
    .poll(() =>
      page.locator('video').evaluate((v: HTMLVideoElement) => v.paused),
    )
    .toBe(false);
  expect(live.seeks).toEqual([]);
  expect(state.errors).toEqual([]);
  expect(live.errors).toEqual([]);
});

test('chapters mark the seek bar, name the current one, and seek from their menu', async ({
  page,
}) => {
  const state = await fixture(page, {
    mode: 'remux',
    chapters: [
      { start: 0, title: 'Opening' },
      { start: 15, title: null },
      { start: 45, title: 'Credits' },
    ],
  });
  await decoded(page);
  const slider = page.getByRole('slider', { name: 'Playback position' });
  // Chapters after the start cut a gap where the thumb stands at their time.
  expect(
    await slider.evaluate((input) =>
      input.style.getPropertyValue('--range-marks'),
    ),
  ).toMatch(/\* 0\.25\).*\* 0\.75\)/);
  await expect(page.locator('.playback-chapter')).toHaveText('· Opening');
  await expect(slider).toHaveAttribute('aria-valuetext', /, Opening$/);
  // Without thumbnails, hovering the bar previews nothing.
  await slider.hover();
  await expect(page.locator('.seek-preview')).toHaveCount(0);
  await page.getByRole('button', { name: 'Chapters', exact: true }).click();
  await expect(
    page.getByRole('menuitemradio', { name: '0:00 · Opening', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page
    .getByRole('menuitemradio', { name: '0:15 · Chapter 2', exact: true })
    .click();
  await expect.poll(() => state.seeks).toEqual([15]);
  await decoded(page);
  await expect(page.locator('.playback-chapter')).toHaveText('· Chapter 2');
  expect(state.errors).toEqual([]);
});

test('YouTube scrolls beneath its toolbar and Kick uses page scrolling', async ({
  page,
}) => {
  const state = await fixture(page, { app: true });
  await page.getByRole('link', { name: 'YouTube', exact: true }).click();
  await expect(page.locator('[data-page-content]')).toHaveAttribute(
    'data-page-phase',
    'idle',
  );
  await expect(page.locator('[data-feed-content] [data-video-id]')).toHaveCount(
    80,
  );
  await page
    .getByRole('button', { name: 'Open watchlists', exact: true })
    .click();
  const workspace = page.locator('.workspace-scroll');
  const sidebar = page.locator('[data-youtube-watchlist-frame]');
  await expect(sidebar).toHaveAttribute('aria-hidden', 'false');
  const viewport = (await workspace.boundingBox())!;
  const youtubeFeed = page.locator('[data-feed-content]');
  const feedViewport = (await youtubeFeed.boundingBox())!;
  const toolbar = page.getByRole('button', { name: 'Sort feed', exact: true });
  const toolbarTop = (await toolbar.boundingBox())!.y;
  expect((await sidebar.boundingBox())!.height).toBeLessThanOrEqual(
    viewport.height,
  );
  const card = page.locator('[data-feed-content] [data-video-id]').first();
  const before = (await card.boundingBox())!.y;
  await youtubeFeed.evaluate((element) => {
    element.scrollTop = 350;
  });
  await expect
    .poll(async () => (await card.boundingBox())!.y)
    .toBeCloseTo(before - 350, 0);
  await expect
    .poll(async () => (await sidebar.boundingBox())!.y)
    .toBeCloseTo(feedViewport.y, 0);
  expect(await workspace.evaluate((element) => element.scrollTop)).toBe(0);
  expect((await toolbar.boundingBox())!.y).toBeCloseTo(toolbarTop, 0);
  await expect(
    page.locator('[data-card-group-header][data-stuck]'),
  ).toHaveCount(1);
  await page.screenshot({ path: '.local/player-ui/youtube-scroll.png' });
  await page.getByRole('link', { name: 'Kick', exact: true }).click();
  await expect(page.locator('[data-page-content]')).toHaveAttribute(
    'data-page-phase',
    'idle',
  );
  await expect
    .poll(() => workspace.evaluate((element) => element.scrollTop))
    .toBe(0);
  await expect(
    page.locator('[data-feed-content] [data-card-grid] > *'),
  ).toHaveCount(80);
  await expect(page.getByText('#Fun', { exact: false })).toHaveCount(80);
  const feed = page.locator('[data-feed-content]');
  const initial = (await feed.boundingBox())!.y;
  await workspace.evaluate((element) => {
    element.scrollTop = 350;
  });
  await expect
    .poll(async () => (await feed.boundingBox())!.y)
    .toBeCloseTo(initial - 350, 0);
  expect(state.errors).toEqual([]);
});

test('failed streams can retry and closing during preparation stops a late session', async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 720 });
  const state = await fixture(page, { fail: true });
  await expect(page.getByRole('alert')).toContainText(
    'The stream is temporarily unavailable',
  );
  await expect(page.getByRole('status')).toHaveCount(0);
  state.fail = false;
  await page.getByRole('button', { name: 'Retry playback' }).click();
  await decoded(page);
  await page.getByRole('button', { name: 'Close player' }).click();
  await expect(page.locator('video')).toHaveCount(0);
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  const pending = await fixture(page, { hold: true });
  pending.metadata.release();
  await expect.poll(() => pending.starts.length).toBe(1);
  await page.getByRole('button', { name: 'Close player' }).click();
  await expect(page.getByRole('region', { name: 'Media player' })).toHaveCount(
    0,
  );
  pending.preparation.release();
  await expect
    .poll(() => pending.progress.some((p) => p.state === 'stopped'))
    .toBe(true);
  expect(pending.errors).toEqual([]);
});

test('a transcode that dies restarts once where it stopped', async ({
  page,
}) => {
  const restarted = await fixture(page, { mode: 'remux', lost: 'once' });
  await decoded(page);
  expect(restarted.seeks).toEqual([0]);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  const lost = await fixture(page, { mode: 'remux', lost: 'always' });
  await expect(page.getByRole('alert')).toContainText('Playback interrupted');
  expect(lost.seeks).toEqual([0]);
  expect(lost.errors).toEqual([]);
});

test('buffered HLS resumes without rebuilding its pipeline and quality changes preserve pause and position', async ({
  page,
}) => {
  const state = await fixture(page, {
    mode: 'remux',
    qualities: [
      { value: '1080p', label: '1080p' },
      { value: '720p', label: '720p' },
    ],
  });
  await decoded(page);
  await expect
    .poll(() => page.locator('video').evaluate((video) => video.currentTime))
    .toBeGreaterThan(0.3);
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  const at = await page.locator('video').evaluate((video) => video.currentTime);
  await page.getByRole('button', { name: 'Play', exact: true }).click();
  await expect
    .poll(() => page.locator('video').evaluate((video) => video.currentTime))
    .toBeGreaterThan(at + 0.2);
  expect(state.seeks).toEqual([]);
  expect(state.starts).toHaveLength(1);
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  const before = await page
    .locator('video')
    .evaluate((video) => video.currentTime);
  await page.getByRole('button', { name: 'Quality', exact: true }).click();
  await expect(page.getByRole('menu', { name: 'Quality' })).not.toContainText(
    'Mbps',
  );
  await page.getByRole('menuitemradio', { name: '720p', exact: true }).click();
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].options.quality).toBe('720p');
  expect(Math.abs(state.starts[1].position - before)).toBeLessThan(0.2);
  await expect(
    page.getByRole('button', { name: 'Play', exact: true }),
  ).toBeEnabled();
  expect(await page.locator('video').evaluate((video) => video.paused)).toBe(
    true,
  );
  await page.getByRole('button', { name: 'Play', exact: true }).click();
  await expect
    .poll(() => page.locator('video').evaluate((video) => video.currentTime))
    .toBeGreaterThan(before + 0.2);
  expect(state.seeks).toEqual([]);
  expect(state.errors).toEqual([]);
});

test('a stalled native video request is retried before metadata arrives', async ({
  page,
}) => {
  await page.clock.install();
  const state = await fixture(page, { hold: true });
  let requests = 0;
  await page.route('**/fixture/video.mp4', (route) => {
    if (++requests > 1) return route.fallback();
  });
  state.metadata.release();
  state.preparation.release();
  state.media.release();
  await expect.poll(() => requests).toBe(1);
  await page.clock.runFor(32000);
  await decoded(page);
  expect(requests).toBeGreaterThan(1);
  expect(state.starts).toHaveLength(1);
});

test('a slow HLS fragment keeps downloading while the playhead waits', async ({
  page,
}) => {
  // Supply bytes over a real socket so Chromium reports partial XHR progress.
  let response: ServerResponse | undefined;
  let requests = 0;
  const server = createServer((_, res) => {
    requests++;
    response = res;
    res.writeHead(200, {
      'Content-Type': 'video/mp2t',
      'Content-Length': segment.length,
      'Access-Control-Allow-Origin': '*',
    });
    res.write(segment.subarray(0, 65536));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const address = server.address();
    if (!address || typeof address === 'string')
      throw new Error('Missing media server port');
    const url = `http://127.0.0.1:${address.port}/slow.ts`;
    const network = await page.context().newCDPSession(page);
    await network.send('Network.enable');
    let requestId = '',
      bytes = 0;
    network.on('Network.responseReceived', (event) => {
      if (event.response.url === url) requestId = event.requestId;
    });
    network.on('Network.dataReceived', (event) => {
      if (event.requestId === requestId) bytes += event.dataLength;
    });
    await page.clock.install();
    const state = await fixture(page, { hold: true, mode: 'remux' });
    await page.context().grantPermissions(['local-network-access'], {
      origin: new URL(page.url()).origin,
    });
    await page.route('**/fixture/index.m3u8', (route) =>
      route.fulfill({
        contentType: 'application/vnd.apple.mpegurl',
        body: `#EXTM3U\n#EXT-X-TARGETDURATION:60\n#EXTINF:60,\n${url}\n#EXT-X-ENDLIST\n`,
      }),
    );
    state.metadata.release();
    state.preparation.release();
    state.media.release();
    for (let chunk = 1; chunk <= 5; chunk++) {
      await expect.poll(() => bytes).toBeGreaterThanOrEqual(chunk * 65536);
      await page.clock.fastForward(10000);
      response!.write(segment.subarray(chunk * 65536, (chunk + 1) * 65536));
    }
    await expect(page.getByRole('alert')).toHaveCount(0);
    response!.end(segment.subarray(6 * 65536));
    await decoded(page);
    expect(requests).toBe(1);
    expect(state.seeks).toEqual([]);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

for (const live of [false, true])
  test(`Retry playback recovers a stalled ${live ? 'live stream' : 'video'} after its stop report hangs`, async ({
    page,
  }, testInfo) => {
    await page.clock.install();
    const state = await fixture(page, { mode: 'remux', stalled: true, live });
    await decoded(page);
    // Let playlist reads settle between watchdog ticks.
    const retry = page.getByRole('button', { name: 'Retry playback' });
    await expect(async () => {
      await page.clock.fastForward(1000);
      await expect(retry).toBeVisible({ timeout: 100 });
    }).toPass({ intervals: [100], timeout: 45000 });
    await expect(page.getByRole('alert')).toContainText(
      'stopped supplying media',
    );
    await testInfo.attach('stalled-stream', {
      body: await page.screenshot({
        path: '.local/player-ui/stalled-stream.png',
      }),
      contentType: 'image/png',
    });
    state.stalled = false;
    // A stop request on the old connection never answers.
    await page.route('**/playback/fixture/progress', (route) => {
      if (route.request().postDataJSON().state !== 'stopped')
        return route.fallback();
    });
    await retry.click();
    await expect.poll(() => state.starts.length).toBe(2);
    const resumed = state.starts[1].position;
    if (live) expect(resumed).toBe(0);
    else expect(resumed).toBeGreaterThan(0);
    await expect
      .poll(() => page.locator('video').evaluate((v) => v.currentTime))
      .toBeGreaterThan(resumed + 0.2);
    await expect(page.getByRole('alert')).toHaveCount(0);
  });

test('Original playback shows its decoded resolution', async ({
  page,
}, testInfo) => {
  await fixture(page, { local: true });
  await decoded(page);
  const quality = page.getByRole('button', { name: 'Quality', exact: true });
  await expect(page.locator('.playback-mode')).toHaveText('540p · Direct play');
  await quality.click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto (540p)', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page
    .getByRole('menuitemradio', { name: 'Original (540p)', exact: true })
    .click();
  await expect(page.locator('.playback-mode')).toHaveText('540p · Direct play');
  await expect(quality).toBeEnabled();
  await quality.click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto', exact: true }),
  ).toHaveAttribute('aria-checked', 'false');
  await testInfo.attach('original-resolution', {
    body: await page.screenshot({
      path: '.local/player-ui/original-resolution.png',
    }),
    contentType: 'image/png',
  });
});

test('a vertical picture is named after its short side', async ({ page }) => {
  await fixture(page, { local: true, portrait: true });
  await decoded(page);
  await expect(page.locator('.playback-mode')).toHaveText('270p · Direct play');
  await page.getByRole('button', { name: 'Quality', exact: true }).click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto (270p)', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await expect(
    page.getByRole('menuitemradio', { name: 'Original (270p)', exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole('menuitemradio', { name: '360p', exact: true }),
  ).toHaveCount(0);
});
test('a stream offering both orientations switches between them in the player', async ({
  page,
}) => {
  const state = await fixture(page, {
    live: true,
    mode: 'remux',
    orientation: 'horizontal',
    qualities: [
      { value: '1080p60', label: '1080p60' },
      { value: '720p60', label: '720p60' },
    ],
  });
  await decoded(page);
  const quality = page.getByRole('button', { name: 'Quality', exact: true });
  const toVertical = page.getByRole('button', {
    name: 'Switch to vertical',
    exact: true,
  });
  const toHorizontal = page.getByRole('button', {
    name: 'Switch to horizontal',
    exact: true,
  });
  expect(state.starts[0].orientation).toBe('horizontal');
  await quality.click();
  await page
    .getByRole('menuitemradio', { name: '720p60', exact: true })
    .click();
  await expect.poll(() => state.starts.length).toBe(2);
  expect(state.starts[1].orientation).toBe('horizontal');
  await expect(toVertical).toBeEnabled();
  await toVertical.click();
  await expect.poll(() => state.starts.length).toBe(3);
  expect(state.starts[2]).toMatchObject({
    orientation: 'vertical',
    options: { quality: '720p60' },
  });
  await expect(toHorizontal).toBeEnabled();
  await expect(toVertical).toHaveCount(0);
  // Another quality stays in the chosen orientation.
  await quality.click();
  await page
    .getByRole('menuitemradio', { name: '1080p60', exact: true })
    .click();
  await expect.poll(() => state.starts.length).toBe(4);
  expect(state.starts[3]).toMatchObject({
    orientation: 'vertical',
    options: { quality: '1080p60' },
  });
  await expect(toHorizontal).toBeEnabled();
  await toHorizontal.click();
  await expect.poll(() => state.starts.length).toBe(5);
  expect(state.starts[4].orientation).toBe('horizontal');
  await expect(toVertical).toBeEnabled();
  expect(state.errors).toEqual([]);
});
test('an orientation falling short of the chosen quality does not lose it', async ({
  page,
}) => {
  const state = await fixture(page, {
    live: true,
    mode: 'remux',
    orientation: 'horizontal',
    qualities: [
      { value: '1080p60', label: '1080p60' },
      { value: '720p60', label: '720p60' },
    ],
    verticalQualities: [{ value: '720p60', label: '720p60' }],
  });
  await decoded(page);
  const quality = page.getByRole('button', { name: 'Quality', exact: true });
  const option = (name: string) =>
    page.getByRole('menuitemradio', { name, exact: true });
  const toVertical = page.getByRole('button', {
    name: 'Switch to vertical',
    exact: true,
  });
  const toHorizontal = page.getByRole('button', {
    name: 'Switch to horizontal',
    exact: true,
  });
  await quality.click();
  await option('1080p60').click();
  await expect.poll(() => state.starts.length).toBe(2);
  await expect(toVertical).toBeEnabled();
  await toVertical.click();
  await expect.poll(() => state.starts.length).toBe(3);
  await expect(toHorizontal).toBeEnabled();
  await quality.click();
  await expect(option('720p60')).toBeChecked();
  await expect(option('1080p60')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await toHorizontal.click();
  await expect.poll(() => state.starts.length).toBe(4);
  expect(state.starts[3]).toMatchObject({
    orientation: 'horizontal',
    options: { quality: '1080p60' },
  });
  await expect(toVertical).toBeEnabled();
  await quality.click();
  await expect(option('1080p60')).toBeChecked();
  expect(state.errors).toEqual([]);
});
test('a switched orientation is remembered on this device', async ({
  page,
}) => {
  const state = await fixture(page, {
    live: true,
    mode: 'remux',
    orientation: 'horizontal',
    qualities: [{ value: '1080p60', label: '1080p60' }],
  });
  await decoded(page);
  const toHorizontal = page.getByRole('button', {
    name: 'Switch to horizontal',
    exact: true,
  });
  await page
    .getByRole('button', { name: 'Switch to vertical', exact: true })
    .click();
  await expect.poll(() => state.starts.length).toBe(2);
  await expect(toHorizontal).toBeEnabled();
  expect(
    await page.evaluate(() =>
      localStorage.getItem('thelxinoe-stream-orientation:fixture'),
    ),
  ).toBe('vertical');
  await page.reload();
  await expect.poll(() => state.starts.length).toBe(3);
  expect(state.starts[2].orientation).toBe('vertical');
  await expect(toHorizontal).toBeEnabled();
  await toHorizontal.click();
  await expect.poll(() => state.starts.length).toBe(4);
  expect(state.starts[3].orientation).toBe('horizontal');
  await expect(
    page.getByRole('button', { name: 'Switch to vertical', exact: true }),
  ).toBeEnabled();
  await page.reload();
  await expect.poll(() => state.starts.length).toBe(5);
  expect(state.starts[4].orientation).toBe('horizontal');
  expect(state.errors).toEqual([]);
});
test('a stream with one orientation has no switch', async ({ page }) => {
  const state = await fixture(page, {
    live: true,
    mode: 'remux',
    qualities: [{ value: '1080p60', label: '1080p60' }],
  });
  await decoded(page);
  await expect(page.getByRole('button', { name: /^Switch to / })).toHaveCount(
    0,
  );
  expect(state.errors).toEqual([]);
});
test('the orientation switch fits the player controls on a phone', async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 360, height: 740 });
  await fixture(page, {
    live: true,
    mode: 'remux',
    orientation: 'horizontal',
    qualities: [{ value: '1080p60', label: '1080p60' }],
  });
  await decoded(page);
  await page.locator('video').hover();
  const fullscreen = page.getByRole('button', {
    name: 'Fullscreen',
    exact: true,
  });
  const toVertical = page.getByRole('button', {
    name: 'Switch to vertical',
    exact: true,
  });
  await expect(toVertical).toBeVisible();
  await expect(fullscreen).toBeVisible();
  const [box, end] = await Promise.all([
    toVertical.boundingBox(),
    fullscreen.boundingBox(),
  ]);
  expect(box!.x).toBeGreaterThanOrEqual(0);
  expect(end!.x + end!.width).toBeLessThanOrEqual(360);
  await testInfo.attach('orientation-switch-phone', {
    body: await page.screenshot({
      path: '.local/player-ui/orientation-switch-phone.png',
    }),
    contentType: 'image/png',
  });
});
test('Auto shows the delivered resolution only when selected', async ({
  page,
}, testInfo) => {
  const state = await fixture(page, {
    live: true,
    mode: 'remux',
    autoQuality: '1080p60',
    qualities: [
      { value: '1080p60', label: '1080p60' },
      { value: '720p60', label: '720p60' },
      { value: '480p', label: '480p' },
    ],
  });
  await decoded(page);
  const quality = page.getByRole('button', { name: 'Quality', exact: true });
  await expect(page.locator('.playback-mode')).toHaveText('1080p60 · Remuxed');
  await quality.click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto (1080p60)', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await page
    .getByRole('menuitemradio', { name: '720p60', exact: true })
    .click();
  await expect(page.locator('.playback-mode')).toHaveText('720p60 · Remuxed');
  await expect(quality).toBeEnabled();
  await quality.click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto', exact: true }),
  ).toHaveAttribute('aria-checked', 'false');
  await expect(
    page.getByRole('menuitemradio', { name: '720p60', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByRole('menu', { name: 'Quality' })).not.toContainText(
    'Auto (',
  );
  await testInfo.attach('manual-quality-menu', {
    body: await page.screenshot({
      path: '.local/player-ui/manual-quality-menu.png',
    }),
    contentType: 'image/png',
  });
  state.autoQuality = '480p';
  await page.getByRole('menuitemradio', { name: 'Auto', exact: true }).click();
  await expect(page.locator('.playback-mode')).toHaveText('480p · Remuxed');
  await expect(quality).toBeEnabled();
  await expect(quality).toHaveAttribute('title', 'Quality: Auto (480p)');
  await quality.click();
  await expect(
    page.getByRole('menuitemradio', { name: 'Auto (480p)', exact: true }),
  ).toHaveAttribute('aria-checked', 'true');
  await testInfo.attach('automatic-quality-menu', {
    body: await page.screenshot({
      path: '.local/player-ui/automatic-quality-menu.png',
    }),
    contentType: 'image/png',
  });
  expect(state.starts.map((start) => start.options.quality)).toEqual([
    'auto',
    '720p60',
    'auto',
  ]);
  expect(state.errors).toEqual([]);
});
