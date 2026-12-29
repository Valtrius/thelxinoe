import { tick } from 'svelte';
import {
  capabilities,
  replayGain,
  type MediaChoice,
  type MediaInfo,
  type Orientation,
  type Playback,
} from './playback';
import { loadMedia } from './playback-media';
import {
  Heartbeat,
  PlaybackSession,
  type ProgressState,
  type SessionApi,
  type SessionSetup,
} from './playback-session';
import { VideoSubtitles } from './video-subtitles.svelte';

/**
 * A seek into media that is not buffered yet waits for this many seconds,
 * instead of resuming and stalling again at the end of a long fragment.
 */
const resumeBuffer = 3;
const stallLimit = 30_000;

export type VideoEngineSetup = {
  loadHls: SessionSetup['loadHls'];
  load?: typeof loadMedia;
  /** The orientation asked of a stream that offers both. */
  orientation?: () => Orientation;
  /** Another video, or the same one again, starts to open. */
  opening?: () => void;
  /** The video played to its end. */
  ended?: () => void;
};

/**
 * Plays one video at a time on the element it is attached to: opens it on the
 * server or from this device, seeks, waits for media, recovers from stalls and
 * from a page that slept, and reports progress until it is closed.
 */
export class VideoEngine {
  /** What plays, or null while it is being prepared. */
  playback = $state.raw<Playback | null>(null);
  info = $state.raw<MediaInfo | null>(null);
  error = $state('');
  /** Playback is being prepared or moved, and takes no other command. */
  busy = $state(true);
  waitingTools = $state(false);
  buffering = $state(true);
  paused = $state(true);
  position = $state(0);
  /** How far media is buffered from the playhead. */
  bufferedTo = $state(0);
  speed = $state(1);
  quality = $state('auto');
  /** The audio track asked for, or null for the server's choice. */
  audio = $state<number | null>(null);
  readonly subtitles = new VideoSubtitles(() => this.playback);
  readonly loading = $derived(!this.error && (this.busy || this.buffering));
  element = $state.raw<HTMLVideoElement>();
  /** Changes when playback needs a new element: a retry's last one may have broken. */
  elementKey = $state(0);

  private choice!: MediaChoice;
  private sessions: SessionApi | undefined;
  /** The playback session whose playback `playback` shows. */
  private session: PlaybackSession | undefined;
  /** Bumped by every open and close, so work in flight knows it was replaced. */
  private generation = 0;
  private preparation = new AbortController();
  private retryPosition: number | undefined;
  private nudged:
    { generation: number; target: number; resume: boolean } | undefined;
  /** Playback is wanted, and waits for enough media after a seek. */
  private holding = false;
  private awaitingAutoplay = false;
  private stalledSince: number | undefined;
  private reloadedAfterStall = false;
  private lastTime = 0;
  private lastBufferedEnd = 0;
  private readonly received = new WeakMap<object, number>();
  private sound:
    | { element: HTMLVideoElement; context: AudioContext; gain: GainNode }
    | undefined;
  private readonly heartbeat: Heartbeat;
  private readonly stallTimer: ReturnType<typeof setInterval>;
  private readonly listening = new AbortController();

  constructor(private readonly setup: VideoEngineSetup) {
    // Progress reports keep the session alive.
    this.heartbeat = new Heartbeat(() => {
      if (this.wake()) return;
      void this.report(this.paused || this.buffering ? 'paused' : 'playing');
    });
    this.stallTimer = setInterval(() => this.watchStall(), 1000);
    const { signal } = this.listening;
    const visible = () => {
      if (document.visibilityState === 'visible') this.wake();
    };
    document.addEventListener('visibilitychange', visible, { signal });
    window.addEventListener('pageshow', visible, { signal });
  }

  /** Attaches the engine to the element that plays. */
  readonly attach = (element: HTMLVideoElement) => {
    this.element = element;
    const listening = new AbortController();
    const on = (events: string[], listener: () => void) => {
      for (const event of events)
        element.addEventListener(event, listener, { signal: listening.signal });
    };
    on(['timeupdate'], () => this.updatePosition());
    on(['progress'], () => {
      this.updateBuffered();
      // Native media can receive bytes before it exposes a playable range.
      if (!this.session?.hls) this.stalledSince = undefined;
    });
    on(['loadstart', 'waiting', 'seeking'], () => this.waiting());
    on(['seeked', 'loadeddata', 'canplay', 'playing'], () => this.ready());
    on(['play'], () => {
      this.paused = false;
      this.ready();
    });
    on(['pause'], () => {
      if (this.holding) return;
      this.session?.activity.setActive(false);
      this.paused = true;
      void this.report('paused');
    });
    on(['ended'], () => void this.end());
    on(['error'], () => {
      if (this.playback)
        this.error =
          'Unable to play this media. Select Auto quality to transcode it.';
    });
    // The element is kept: closing still has to empty it.
    return () => listening.abort();
  };

  open(choice: MediaChoice) {
    this.choice = choice;
    this.retryPosition = undefined;
    this.info = null;
    return this.prepare(true);
  }
  /** Opens the same video again where it stopped. */
  retry(autoplay = true) {
    if (this.playback)
      this.retryPosition = this.playback.live ? 0 : this.position;
    return this.prepare(autoplay, true);
  }

  private async prepare(autoplay: boolean, again = false) {
    this.setup.opening?.();
    this.preparation.abort();
    const preparation = (this.preparation = new AbortController());
    const revision = ++this.generation;
    this.waitingTools = false;
    await this.exclusively(async () => {
      this.buffering = true;
      await this.stop();
      if (revision !== this.generation) return;
      if (again) this.elementKey++;
      this.position = this.retryPosition ?? 0;
      let play = autoplay;
      if (!this.info) {
        play = true;
        const { info, sessions } = await (this.setup.load ?? loadMedia)(
          this.choice,
          {
            signal: preparation.signal,
            waiting: (value) => {
              if (revision === this.generation) this.waitingTools = value;
            },
          },
        );
        if (revision !== this.generation) return;
        this.info = info;
        this.sessions = sessions;
        this.quality = info.preferences.quality;
        this.audio = null;
        this.subtitles.reset(info.preferences.subtitle_size);
      }
      await this.start(this.retryPosition, play);
    });
  }
  /** Runs `work` while no other command is taken; a later open replaces it. */
  private async exclusively(work: () => Promise<unknown>) {
    const revision = this.generation;
    this.busy = true;
    this.error = '';
    try {
      await work();
    } catch (error) {
      if (revision === this.generation) this.error = String(error);
    } finally {
      if (revision === this.generation) this.busy = false;
    }
  }

  private async start(at?: number, autoplay = true) {
    const revision = this.generation;
    const { choice } = this;
    const opened = await PlaybackSession.open(
      {
        choice,
        options: {
          quality: this.quality,
          audio: this.audio,
          subtitle: this.subtitles.request,
          capabilities: {
            ...capabilities(
              this.info?.sources.find(
                (source) => !choice.fileId || source.id === choice.fileId,
              )?.probe,
            ),
            burn_subtitles: true,
          },
        },
        at,
        preparation: {
          signal: this.preparation.signal,
          waiting: (value) => {
            if (revision === this.generation) this.waitingTools = value;
          },
        },
        orientation: this.setup.orientation?.(),
      },
      this.sessionSetup(),
    );
    if (revision === this.generation && this.session) await this.stop();
    if (revision !== this.generation) {
      await opened.abandon();
      return;
    }
    const { playback } = opened;
    this.session = opened;
    this.playback = playback;
    if (playback.qualities?.length && this.quality.endsWith('mbps'))
      this.quality = 'auto';
    this.position = playback.position;
    this.subtitles.follow(playback.selected_subtitle);
    // The element renders the tracks of this playback first.
    await tick();
    if (revision !== this.generation || !this.element) return;
    this.reloadedAfterStall = false;
    await opened.attach(this.element, playback.position, autoplay);
  }
  private sessionSetup(): SessionSetup {
    return {
      api: this.sessions,
      loadHls: this.setup.loadHls,
      // A transcode's playlist grows as it plays; it isn't a live stream to follow.
      hls: (playback) => ({
        ...(playback.live ? {} : { liveSyncDurationCount: 1000 }),
        maxLiveSyncPlaybackRate: 1,
      }),
      seekAtStart: true,
      abortableReports: true,
      hooks: {
        attaching: (opened, autoplay) => {
          this.buffering = true;
          this.stalledSince = undefined;
          this.lastBufferedEnd = 0;
          this.awaitingAutoplay = autoplay;
          this.holding = false;
          this.element!.playbackRate = this.speed;
          if (!opened.playback.video) return this.connectSound(opened.playback);
        },
        play: () => {
          this.awaitingAutoplay = false;
          const playing = this.playback;
          void this.element!.play().catch(() => {
            // A seek before playback starts interrupts this request; it resumes
            // when the seek has enough media.
            if (this.playback === playing && !this.holding) {
              this.paused = true;
              this.ready();
            }
          });
        },
        buffered: () => {
          this.updateBuffered();
          this.release();
        },
        moved: (opened) => {
          this.playback = opened.playback;
          this.showSubtitles();
          this.position = opened.playback.position;
          this.reloadedAfterStall = false;
        },
        // A transcode that died, such as on a failed GPU, restarts once where it stopped.
        restart: () => {
          if (this.busy) return false;
          // A failed restart reports its own error.
          void this.seek(this.position);
          return true;
        },
        interrupted: () => {
          this.error =
            'Playback interrupted. Try seeking or reopening this item.';
          this.element?.pause();
        },
        refused: (opened, error) => {
          if (this.session !== opened) return;
          this.error = String(error);
          this.element?.pause();
        },
      },
    };
  }
  /** Plays music through a gain that evens out its loudness. */
  private async connectSound(playback: Playback) {
    const element = this.element!;
    if (this.sound?.element !== element) {
      await this.sound?.context.close();
      const context = new AudioContext();
      const gain = context.createGain();
      context
        .createMediaElementSource(element)
        .connect(gain)
        .connect(context.destination);
      this.sound = { element, context, gain };
    }
    this.sound.gain.gain.value = replayGain(
      playback.probe,
      playback.replay_gain,
    );
    await this.sound.context.resume();
  }

  private report(state: ProgressState) {
    return this.session?.report(state, this.position) ?? Promise.resolve();
  }
  private async stop() {
    const stopped = this.session?.stop(this.position);
    this.session = undefined;
    this.playback = null;
    this.paused = true;
    this.holding = false;
    this.bufferedTo = 0;
    const { element, sound } = this;
    if (element) {
      element.onloadedmetadata = null;
      element.pause();
      element.removeAttribute('src');
      element.load();
    }
    this.sound = undefined;
    await sound?.context.close();
    await stopped;
  }
  /** Drops whatever is being prepared and silences the video, which `close` then ends. */
  leave() {
    this.preparation.abort();
    this.generation++;
    this.element?.pause();
  }
  close() {
    this.leave();
    this.heartbeat.stop();
    clearInterval(this.stallTimer);
    this.listening.abort();
    void this.stop();
  }

  /**
   * A page frozen in the background, as phones freeze one, misses its
   * heartbeats: the server ends its session, and the video may not play again.
   * Playback opens again where it stopped, playing only if it was.
   */
  private wake(play = this.playing) {
    const slept = this.heartbeat.lapsed;
    this.heartbeat.heard();
    if (!slept || this.busy || (!this.playback && !this.error)) return false;
    void this.retry(play);
    return true;
  }

  /** Playback goes on, or waits for media to go on. */
  private get playing() {
    return this.holding || this.element?.paused === false;
  }
  private bufferedAhead() {
    const { buffered, currentTime } = this.element!;
    for (let index = 0; index < buffered.length; index++)
      if (
        buffered.start(index) <= currentTime + 0.25 &&
        currentTime < buffered.end(index)
      )
        return buffered.end(index) - currentTime;
    return 0;
  }
  private updateBuffered() {
    if (this.session && this.element)
      this.bufferedTo = this.session.timeline(
        this.element.currentTime + this.bufferedAhead(),
      );
  }
  private updatePosition() {
    const { element, playback } = this;
    if (
      playback &&
      this.session &&
      !this.busy &&
      element!.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
    )
      this.position = Math.min(
        playback.live ? Number.POSITIVE_INFINITY : playback.duration,
        this.session.timeline(element!.currentTime),
      );
    this.updateBuffered();
  }
  private waiting() {
    if (!this.playback) return;
    this.buffering = true;
    if (this.session?.activity.setActive(false)) void this.report('paused');
  }
  private ready() {
    if (this.holding) {
      this.release();
      if (this.holding) return;
    }
    const element = this.element!;
    if (
      this.playback &&
      !element.seeking &&
      element.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
    ) {
      this.buffering = false;
      if (this.session?.activity.setActive(!element.paused))
        void this.report(element.paused ? 'paused' : 'playing');
    }
  }
  private hold() {
    this.holding = true;
    this.buffering = true;
    this.element!.pause();
  }
  private release() {
    const { element } = this;
    if (!this.holding || !element || element.seeking) return;
    const ahead = this.bufferedAhead();
    const end = Number.isFinite(element.duration)
      ? element.duration
      : Number.POSITIVE_INFINITY;
    if (ahead < resumeBuffer && element.currentTime + ahead < end - 0.25)
      return;
    this.holding = false;
    void element.play().catch(() => {
      // Another seek interrupted this request and resumes when it can.
      if (this.holding) return;
      this.paused = true;
      this.ready();
    });
  }
  private receivingFragments() {
    const hls = this.session?.hls;
    if (!hls) return false;
    const { main, audio } = hls.inFlightFragments;
    let progress = false;
    for (const fragment of [main.frag, audio?.frag]) {
      if (!fragment) continue;
      const { loaded } = fragment.stats;
      if (loaded > (this.received.get(fragment) ?? 0)) progress = true;
      this.received.set(fragment, loaded);
    }
    return progress;
  }
  private watchStall() {
    this.release();
    const { element } = this;
    if (!element) return;
    if (
      !this.playback ||
      this.busy ||
      (!this.playing && !this.awaitingAutoplay) ||
      this.error ||
      element.ended
    ) {
      this.stalledSince = undefined;
      this.lastTime = element.currentTime;
      return;
    }
    const bufferedEnd = element.currentTime + this.bufferedAhead();
    if (
      this.receivingFragments() ||
      bufferedEnd > this.lastBufferedEnd ||
      element.currentTime !== this.lastTime
    )
      this.stalledSince = undefined;
    this.lastBufferedEnd = bufferedEnd;
    this.lastTime = element.currentTime;
    this.stalledSince ??= performance.now();
    if (performance.now() - this.stalledSince < stallLimit) return;
    if (!this.reloadedAfterStall && this.session) {
      const revision = this.generation;
      this.reloadedAfterStall = true;
      void this.session.attach(element, this.position, true).catch((error) => {
        if (this.generation === revision) this.error = String(error);
      });
      return;
    }
    this.error =
      'The stream stopped supplying media. Try seeking or reopening this item.';
    this.holding = false;
    element.pause();
  }

  async seek(at: number, resume?: boolean) {
    const { session } = this;
    if (!session || session.playback.live) return;
    const play = resume ?? this.playing;
    if (session.playback.mode === 'direct') {
      await session.seek(at);
      this.position = at;
      if (play && session.hls && this.bufferedAhead() < resumeBuffer)
        this.hold();
      await this.report(play ? 'playing' : 'paused');
      return;
    }
    if (this.busy) return;
    const revision = this.generation;
    await this.exclusively(async () => {
      this.element!.pause();
      const moved = await session.seek(at, {
        autoplay: play,
        current: () => revision === this.generation && this.session === session,
      });
      if (moved) await this.report(play ? 'playing' : 'paused');
    });
  }
  seekBy(seconds: number) {
    const { playback } = this;
    if (!playback || playback.live) return;
    if (this.busy && playback.mode !== 'direct') return;
    void this.seek(this.within(this.position + seconds));
  }
  /** Seeks by `seconds` more than the nudges still being carried out. */
  async nudge(seconds: number) {
    const { playback, generation } = this;
    if (!playback || playback.live) return;
    const pending =
      this.nudged?.generation === generation ? this.nudged : undefined;
    if (this.busy && !pending) return;
    const target = this.within((pending?.target ?? this.position) + seconds);
    if (pending) {
      pending.target = target;
      return;
    }
    const nudge = { generation, target, resume: this.playing };
    this.nudged = nudge;
    try {
      while (this.nudged === nudge && nudge.generation === this.generation) {
        const { target } = nudge;
        await this.seek(target, nudge.resume);
        if (target === nudge.target) break;
      }
    } finally {
      if (this.nudged === nudge) this.nudged = undefined;
    }
  }
  private within(at: number) {
    return Math.max(0, Math.min(this.playback!.duration, at));
  }
  /** Frames per second of the picture, when the file says. */
  get frameRate() {
    const stream = this.playback?.probe.streams?.find(
      (candidate) => candidate.codec_type === 'video',
    );
    return (
      parseFrameRate(stream?.avg_frame_rate) ??
      parseFrameRate(stream?.r_frame_rate)
    );
  }
  stepFrame(direction: -1 | 1) {
    const { playback, session, element } = this;
    if (!playback?.video || playback.live || this.busy || !element?.paused)
      return;
    const end = Number.isFinite(element.duration)
      ? element.duration
      : session!.mediaTime(playback.duration);
    element.currentTime = Math.max(
      0,
      Math.min(end, element.currentTime + direction / (this.frameRate ?? 30)),
    );
    this.position = Math.min(
      playback.duration,
      session!.timeline(element.currentTime),
    );
    void this.report('paused');
  }
  changeSpeed(delta: number) {
    this.speed = Math.max(
      0.25,
      Math.min(2, Math.round((this.speed + delta) * 4) / 4),
    );
    if (this.element) this.element.playbackRate = this.speed;
  }

  /** Starts the stream again where it is, with what changed in the options asked for. */
  change(options: { quality?: string; audio?: number | null } = {}) {
    if (options.quality !== undefined) this.quality = options.quality;
    if (options.audio !== undefined) this.audio = options.audio;
    const at = this.position;
    const autoplay = this.playing;
    return this.exclusively(async () => {
      this.element?.pause();
      await this.start(at, autoplay);
    });
  }
  selectSubtitle(id: string) {
    const restart = this.subtitles.restarts(id);
    if (restart && this.busy) return;
    this.subtitles.choose(id);
    if (restart) void this.change();
    else this.showSubtitles();
  }
  toggleSubtitles() {
    const id = this.subtitles.toggled;
    if (id) this.selectSubtitle(id);
  }
  /** Shows the subtitles `seconds` later; false when none can move. */
  shiftSubtitles(seconds: number) {
    if (!this.subtitles.shift(seconds)) return false;
    this.showSubtitles();
    return true;
  }
  /** Applies the selected subtitle to the element's tracks as they load. */
  readonly showSubtitles = () => {
    if (this.element) this.subtitles.show(this.element);
  };

  async toggle() {
    const { playback, element } = this;
    if (!playback || !element || this.busy) return;
    if (this.holding) {
      // Pausing while a seek waits for media keeps playback paused.
      this.holding = false;
      this.paused = true;
      this.session?.activity.setActive(false);
      void this.report('paused');
      return;
    }
    const revision = this.generation;
    if (!playback.live && this.position >= playback.duration - 0.1) {
      await this.exclusively(async () => {
        await this.stop();
        if (revision === this.generation) await this.start(0);
      });
      return;
    }
    if (!element.paused) {
      element.pause();
      return;
    }
    if (this.wake(true)) return;
    await this.sound?.context.resume();
    if (revision !== this.generation || this.playback !== playback) return;
    // A transcode's playlist may no longer hold what a long pause left behind.
    const first = this.session?.hls?.latestLevelDetails?.fragments[0];
    const expired = first && element.currentTime < first.start;
    const buffered = Array.from({ length: element.buffered.length }).some(
      (_, index) =>
        element.currentTime >= element.buffered.start(index) &&
        element.currentTime < element.buffered.end(index),
    );
    if (playback.mode !== 'direct' && !playback.live && expired && !buffered)
      await this.seek(this.position, true);
    else await element.play().catch((error) => (this.error = String(error)));
  }
  /** Counts the video as played to its end, wherever it is. */
  finish() {
    if (this.playback && !this.playback.live)
      this.position = this.playback.duration;
  }
  private async end() {
    this.session?.activity.setActive(false);
    if (!this.playback) return;
    const revision = this.generation;
    this.finish();
    await this.report('stopped');
    // The next episode may already be opening.
    if (revision !== this.generation) return;
    this.paused = true;
    this.setup.ended?.();
  }
}

function parseFrameRate(value?: string) {
  if (!value) return undefined;
  const [numerator, denominator = '1'] = value.split('/');
  const rate = Number(numerator) / Number(denominator);
  return Number.isFinite(rate) && rate > 0 ? rate : undefined;
}
