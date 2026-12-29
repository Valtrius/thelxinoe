// @vitest-environment svelte-environment
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { MediaChoice, MediaInfo, Playback, Preparation } from './playback';
import type { ProgressReport, SessionRequest } from './playback-session';
import type { LoadedMedia } from './playback-media';
import { ApiError } from './api';
import { VideoEngine, type VideoEngineSetup } from './video-engine.svelte';

/** A video element that plays only what the test buffers. */
class ScriptedVideo extends EventTarget {
  currentTime = 0;
  duration = 600;
  readyState = 0;
  paused = true;
  ended = false;
  seeking = false;
  playbackRate = 1;
  src = '';
  sources: string[] = [];
  textTracks: { id: string; mode: string; cues: object[] }[] = [];
  onloadedmetadata: (() => void) | null = null;
  ranges: [number, number][] = [];
  get buffered() {
    return {
      length: this.ranges.length,
      start: (index: number) => this.ranges[index][0],
      end: (index: number) => this.ranges[index][1],
    };
  }
  canPlayType = () => '';
  private starting?: { resolve: () => void; reject: (error: Error) => void };
  /** Resolves once there is media, unless a pause interrupts it. */
  play = () => {
    if (this.paused) {
      this.paused = false;
      this.emit('play');
    }
    return new Promise<void>((resolve, reject) => {
      if (this.readyState) resolve();
      else this.starting = { resolve, reject };
    });
  };
  pause = () => {
    if (this.paused) return;
    this.paused = true;
    this.starting?.reject(new DOMException('Interrupted', 'AbortError'));
    this.starting = undefined;
    this.emit('pause');
  };
  removeAttribute = () => (this.src = '');
  load = () => {
    this.readyState = 0;
    this.currentTime = 0;
    this.ranges = [];
  };
  emit(type: string) {
    this.dispatchEvent(new Event(type));
  }
  /** Media arrives between these seconds, and the element can show it. */
  supply(from: number, to: number) {
    if (!this.ranges.length) this.onloadedmetadata?.();
    this.ranges = [[from, to]];
    this.readyState = 4;
    this.starting?.resolve();
    this.starting = undefined;
    this.emit('progress');
    this.emit('canplay');
  }
  move(to: number) {
    this.currentTime = to;
    this.emit('timeupdate');
  }
}
/** hls.js, whose downloads the test scripts. */
class ScriptedHls {
  static Events = { MANIFEST_PARSED: 'manifest', FRAG_BUFFERED: 'buffered' };
  static isSupported = () => true;
  static last: ScriptedHls;
  inFlightFragments = {
    main: { frag: null as { stats: { loaded: number } } | null },
  };
  latestLevelDetails = undefined;
  handlers = new Map<string, () => void>();
  constructor() {
    ScriptedHls.last = this;
  }
  loadSource() {}
  attachMedia() {}
  destroy() {}
  on(event: string, handler: () => void) {
    this.handlers.set(event, handler);
  }
}

const choice = (id: string): MediaChoice => ({ id, title: id });
const info = {
  sources: [],
  watched: false,
  progress: [],
  preferences: { quality: 'auto', subtitle_size: 1 },
} as unknown as MediaInfo;

let video: ScriptedVideo;
let page: EventTarget & { visibilityState: string };
let started: SessionRequest[];
let reports: ProgressReport[];
let seeks: { position: number; answer: () => Promise<void> }[];
let delivered: Partial<Playback>;
let refusal: unknown;
let engine: VideoEngine;
const settled = async () => {
  await vi.advanceTimersByTimeAsync(0);
};

const sessions: LoadedMedia['sessions'] = {
  async prepare(request) {
    started.push(request);
    const position = request.at ?? 0;
    return {
      id: `session-${started.length}`,
      url: '/video.mp4',
      mode: 'direct',
      position,
      timeline_start: 0,
      duration: 600,
      video: true,
      tracks: [],
      subtitles: [],
      selected_subtitle: null,
      chapters: [],
      probe: {},
      replay_gain: 'off',
      ...delivered,
    } as unknown as Playback;
  },
  async progress(_id, report) {
    if (refusal) throw refusal;
    reports.push(report);
  },
  seek: (_id, position) =>
    new Promise((resolve) =>
      seeks.push({
        position,
        answer: () => (
          resolve({ url: '/moved.mp4', timeline_start: position, position }),
          settled()
        ),
      }),
    ),
  keepalive: async () => {},
  end: async () => {},
};

function create(setup: Partial<VideoEngineSetup> = {}) {
  engine = new VideoEngine({
    loadHls: () => ScriptedHls as never,
    load: async () => ({ info, sessions }),
    ...setup,
  });
  engine.attach(video as unknown as HTMLVideoElement);
  return engine;
}
/** Opens a video that plays with its first minute buffered. */
async function play(playback: Partial<Playback> = {}) {
  delivered = playback;
  create();
  await engine.open(choice('film'));
  video.supply(0, 60);
  await settled();
}

beforeEach(() => {
  vi.useFakeTimers();
  video = new ScriptedVideo();
  started = [];
  reports = [];
  seeks = [];
  delivered = {};
  refusal = undefined;
  page = Object.assign(new EventTarget(), {
    visibilityState: 'visible',
    createElement: () => ({ canPlayType: () => '' }),
  });
  vi.stubGlobal('document', page);
  vi.stubGlobal('window', new EventTarget());
  vi.stubGlobal('location', { href: 'http://localhost/' });
  vi.stubGlobal('HTMLMediaElement', { HAVE_CURRENT_DATA: 2 });
});
afterEach(() => {
  engine.close();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it('plays only the last video opened, and ends the session of one that arrives late', async () => {
  const loads: { id: string; answer: () => void; signal: AbortSignal }[] = [];
  create({
    load: ({ id }: MediaChoice, { signal }: Preparation) =>
      new Promise((resolve) =>
        loads.push({ id, signal, answer: () => resolve({ info, sessions }) }),
      ),
  });
  void engine.open(choice('first'));
  await settled();
  void engine.open(choice('second'));
  await settled();
  expect(loads[0].signal.aborted).toBe(true);
  loads[1].answer();
  loads[0].answer();
  await settled();
  expect(started.map((request) => request.choice.id)).toEqual(['second']);
  expect(engine.busy).toBe(false);

  let prepared!: () => void;
  const { prepare } = sessions!;
  sessions!.prepare = (request) =>
    new Promise((resolve) => (prepared = () => resolve(prepare(request))));
  void engine.open(choice('third'));
  await settled();
  loads[2].answer();
  await settled();
  engine.close();
  await settled();
  const before = reports.length;
  prepared();
  await settled();
  sessions!.prepare = prepare;
  expect(reports.slice(before)).toMatchObject([{ state: 'stopped' }]);
  expect(video.src).toBe('');
});

it('waits after a seek until enough media follows it', async () => {
  await play({ url: '/video.m3u8' });
  ScriptedHls.last.handlers.get('manifest')!();
  expect(engine.paused).toBe(false);
  await engine.seek(300);
  expect(video.paused).toBe(true);
  expect(engine.buffering).toBe(true);
  // Waiting is not a pause: the user still sees playback under way.
  expect(engine.paused).toBe(false);
  video.supply(299, 301);
  expect(video.paused).toBe(true);
  video.supply(299, 304);
  expect(video.paused).toBe(false);
  expect(engine.buffering).toBe(false);
});

it('stays paused when the user pauses while a seek waits for media', async () => {
  await play({ url: '/video.m3u8' });
  ScriptedHls.last.handlers.get('manifest')!();
  await engine.seek(300);
  await engine.toggle();
  expect(engine.paused).toBe(true);
  video.supply(299, 330);
  await vi.advanceTimersByTimeAsync(2000);
  expect(video.paused).toBe(true);
  expect(engine.buffering).toBe(false);
});

it('still means to play when a seek interrupts a start that waits for media', async () => {
  delivered = { url: '/video.m3u8' };
  create();
  await engine.open(choice('film'));
  ScriptedHls.last.handlers.get('manifest')!();
  await engine.seek(45);
  await settled();
  expect(engine.paused).toBe(false);
  expect(engine.buffering).toBe(true);
  video.supply(44, 60);
  expect(video.paused).toBe(false);
});

it('reloads a video whose first bytes never arrive', async () => {
  create();
  await engine.open(choice('film'));
  const reload = vi.fn();
  Object.defineProperty(video, 'src', { set: reload, get: () => '' });
  await vi.advanceTimersByTimeAsync(32_000);
  expect(reload).toHaveBeenCalledOnce();
  expect(engine.error).toBe('');
});

it('gathers the nudges made during a slow seek into one more seek', async () => {
  await play({ mode: 'transcode' });
  video.pause();
  void engine.nudge(10);
  void engine.nudge(10);
  void engine.nudge(10);
  await settled();
  expect(seeks.map((seek) => seek.position)).toEqual([10]);
  await seeks[0].answer();
  expect(seeks.map((seek) => seek.position)).toEqual([10, 30]);
  await seeks[1].answer();
  video.supply(0, 60);
  expect(engine.position).toBe(30);
  expect(engine.busy).toBe(false);
  expect(video.paused).toBe(true);
});

it('reloads a stalled video once, then offers to retry where it stopped', async () => {
  await play();
  video.move(40);
  const reload = vi.fn();
  Object.defineProperty(video, 'src', { set: reload, get: () => '' });
  await vi.advanceTimersByTimeAsync(32_000);
  expect(reload).toHaveBeenCalledOnce();
  expect(engine.error).toBe('');
  await vi.advanceTimersByTimeAsync(32_000);
  expect(engine.error).toContain('stopped supplying media');
  const element = engine.elementKey;
  void engine.retry();
  await settled();
  expect(engine.elementKey).toBe(element + 1);
  expect(started.map((request) => request.at)).toEqual([undefined, 40]);
  expect(engine.error).toBe('');
});

it('retries a stalled live stream from now, whatever its position', async () => {
  await play({ live: true });
  video.move(40);
  void engine.retry();
  await settled();
  expect(started[1].at).toBe(0);
});

it('does not give up on a slow fragment that keeps arriving', async () => {
  await play({ url: '/video.m3u8', mode: 'transcode' });
  ScriptedHls.last.handlers.get('manifest')!();
  const frag = { stats: { loaded: 0 } };
  ScriptedHls.last.inFlightFragments.main.frag = frag;
  for (let step = 0; step < 9; step++) {
    frag.stats.loaded += 1000;
    await vi.advanceTimersByTimeAsync(10_000);
  }
  expect(engine.error).toBe('');
  await vi.advanceTimersByTimeAsync(70_000);
  expect(engine.error).toContain('stopped supplying media');
});

for (const playing of [false, true])
  it(`opens a ${playing ? 'playing' : 'paused'} video again when the page slept past its session`, async () => {
    await play();
    video.move(40);
    if (!playing) video.pause();
    await settled();
    // A frozen page runs no timer.
    vi.setSystemTime(Date.now() + 5 * 60_000);
    page.dispatchEvent(new Event('visibilitychange'));
    await settled();
    expect(started.map((request) => request.at)).toEqual([undefined, 40]);
    video.supply(0, 60);
    await settled();
    expect(video.paused).toBe(!playing);
  });

it('counts only the time that plays', async () => {
  await play();
  await vi.advanceTimersByTimeAsync(5000);
  video.move(5);
  video.pause();
  await vi.advanceTimersByTimeAsync(5000);
  await engine.seek(45);
  video.emit('seeked');
  await vi.advanceTimersByTimeAsync(5000);
  engine.close();
  await settled();
  expect(reports.at(-1)).toMatchObject({ state: 'stopped', position: 45 });
  expect(reports.at(-1)!.active_seconds).toBeCloseTo(5, 1);
});

it('plays through lost reports, until the server refuses the session', async () => {
  await play();
  refusal = new TypeError('Failed to fetch');
  await vi.advanceTimersByTimeAsync(20_000);
  expect(engine.error).toBe('');
  expect(video.paused).toBe(false);
  refusal = new ApiError(404, 'gone', 'Playback session refused.');
  await vi.advanceTimersByTimeAsync(10_000);
  expect(engine.error).toContain('Playback session refused.');
  expect(video.paused).toBe(true);
});

it('keeps the pause and the position when an option changes', async () => {
  await play();
  video.move(40);
  video.pause();
  await engine.change({ quality: '720p' });
  video.supply(0, 60);
  await settled();
  expect(started[1]).toMatchObject({ at: 40, options: { quality: '720p' } });
  expect(video.paused).toBe(true);
});

it('transcodes again only for a subtitle the picture has to carry', async () => {
  const track = (id: string, url: string | null) => ({
    id,
    url,
    language: 'en',
    title: id,
  });
  await play({ subtitles: [track('text', '/text.vtt'), track('image', null)] });
  engine.toggleSubtitles();
  expect(engine.subtitles.selected).toBe('text');
  expect(started).toHaveLength(1);
  engine.selectSubtitle('image');
  await settled();
  expect(started[1].options.subtitle).toBe('image');
});

it('starts over once it has ended', async () => {
  const ended = vi.fn();
  create({ ended });
  await engine.open(choice('film'));
  video.supply(0, 600);
  video.move(599);
  video.ended = true;
  video.paused = true;
  video.emit('ended');
  await settled();
  expect(ended).toHaveBeenCalledOnce();
  expect(reports.at(-1)).toMatchObject({ state: 'stopped', position: 600 });
  video.ended = false;
  await engine.toggle();
  expect(started[1].at).toBe(0);
});
