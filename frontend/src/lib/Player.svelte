<script lang="ts">
  import Button from './ui/Button.svelte';
  import SeekRange from './SeekRange.svelte';
  import { twMerge } from 'tailwind-merge';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Hls from 'hls.js';
  import {
    AlertCircle,
    AudioLines,
    Captions,
    ListVideo,
    Settings2,
    LoaderCircle,
    Maximize,
    Minimize,
    Pause,
    Play,
    RectangleHorizontal,
    RectangleVertical,
    Volume2,
    VolumeX,
    X,
  } from '@lucide/svelte';
  import SegmentSkip from './SegmentSkip.svelte';
  import PlayerOption from './PlayerOption.svelte';
  import StyledSubtitles from './StyledSubtitles.svelte';
  import { chapterAt, chapterMarks, chapterTitle } from './chapters';
  import { playerHandleReveal, playerReveal } from './player-reveal';
  import { api } from './api';
  import {
    appearance,
    streamOrientation,
    updateAppearance,
    videoMuted,
  } from './appearance';
  import { compactViewport, touchDevice } from './responsive';
  import {
    capabilities,
    qualityOptions,
    mediaUrl,
    playbackRequest,
    time,
    replayGain,
    shortSide,
    type MediaChoice,
    type MediaInfo,
    type Playback,
    type Preferences,
  } from './playback';
  import {
    Heartbeat,
    PlaybackSession,
    sessionLifetime,
    type ProgressState,
    type SessionApi,
    type SessionSetup,
  } from './playback-session';
  import { deviceCopies } from './device-copies/copies.svelte';
  import {
    copyInfo,
    copyPreferences,
    copySessions,
  } from './device-copies/session';
  let {
    choice,
    closed,
    ended,
    advance,
    resizable = false,
    music = false,
  }: {
    choice: MediaChoice;
    closed: () => void;
    ended?: () => void;
    /** Plays the next episode when this one finishes. */
    advance?: (next: MediaChoice) => void;
    resizable?: boolean;
    /** Streamed music keeps the music volume and ignores device rotation. */
    music?: boolean;
  } = $props();
  const playerId = $props.id();
  const canResize = $derived(resizable && !compactViewport.current);
  let videoAspectRatio = $state(16 / 9);
  let videoSide = $state(0);
  const deliveredQuality = $derived.by(() => {
    if (!active?.video) return undefined;
    if (active.quality) return active.quality;
    const stream = active.probe.streams?.find((s) => s.codec_type === 'video');
    const side = videoSide || shortSide(stream);
    const fps =
      parseFrameRate(stream?.avg_frame_rate) ??
      parseFrameRate(stream?.r_frame_rate);
    return side
      ? `${side}p${fps && fps > 30 ? Math.round(fps) : ''}`
      : undefined;
  });
  let resizedHeight = $state<number | null>(null);
  let viewportHeight = $state(window.innerHeight);
  const minimumHeight = 210;
  const maximumHeight = $derived(Math.max(minimumHeight, viewportHeight - 120));
  const boundedHeight = $derived(
    resizedHeight === null
      ? undefined
      : Math.max(minimumHeight, Math.min(maximumHeight, resizedHeight)),
  );
  let drag: { pointer: number; y: number; height: number } | undefined;
  function resizeBy(height: number, persist = false) {
    const next = Math.max(minimumHeight, Math.min(maximumHeight, height));
    resizedHeight = next;
    if (persist) updateAppearance({ player_height: next });
  }
  function resetHeight() {
    resizedHeight = null;
    updateAppearance({ player_height: null });
  }
  function finishResize() {
    if (!drag) return;
    drag = undefined;
    updateAppearance({ player_height: resizedHeight });
  }
  let player = $state<HTMLVideoElement>() as HTMLVideoElement;
  let container = $state<HTMLElement>() as HTMLElement;
  let header = $state<HTMLElement>(),
    controls = $state<HTMLElement>();
  // The picture between the header and control rows, without their gradients.
  let centerBounds = $state({ top: 0, bottom: 0 });
  const interrupted =
    'Playback interrupted. Try seeking or reopening this item.';
  let active = $state<Playback | null>(null),
    info = $state<MediaInfo | null>(null),
    error = $state(''),
    busy = $state(true),
    waitingTools = $state(false),
    buffering = $state(true),
    paused = $state(true),
    position = $state(0),
    quality = $state('auto'),
    audio = $state<number | null>(null),
    subtitle = $state('off'),
    controlsVisible = $state(true),
    controlFocused = $state(false),
    optionMenu = $state<string | null>(null),
    playerHeight = $state(0),
    nativeFullscreen = $state(false),
    viewportFullscreen = $state(false),
    speed = $state(1);
  // An orientation can fall short of the quality asked for. The request stays
  // as it was, so switching back restores it, and the menu marks what plays.
  const menuQuality = $derived(
    quality === 'auto' ||
      !active?.qualities?.length ||
      active.qualities.some((item) => item.value === quality)
      ? quality
      : (active.quality ?? 'auto'),
  );
  // Phones and tablets play video at the device volume. Streamed music keeps
  // its own mute instead of changing the remembered video mute.
  const deviceVolume = $derived(touchDevice.current && !music);
  let musicMuted = $state(false);
  const muted = $derived(!deviceVolume && (music ? musicMuted : $videoMuted));
  function setMuted(value: boolean) {
    if (music) musicMuted = value;
    else videoMuted.set(value);
  }
  const volume = $derived(deviceVolume ? 1 : $appearance.audio_volume);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  const fullscreen = $derived(nativeFullscreen || viewportFullscreen);
  let rotationFullscreen = false;
  let fullscreenRevision = 0;
  let clickTimer: ReturnType<typeof setTimeout> | undefined;
  let pausedBeforeClick = true;
  let sideTap: { side: -1 | 1; time: number } | undefined;
  let tapSeek:
    { revision: number; target: number; resume: boolean } | undefined;
  // The held seek-bar value while dragging, for the labels that follow it.
  let scrub = $state<number | null>(null);
  const chapters = $derived(active?.chapters ?? []);
  const chapter = $derived(chapterAt(chapters, position));
  const heldChapter = $derived(chapterAt(chapters, scrub ?? position));
  const chapterGaps = $derived(chapterMarks(chapters, active?.duration ?? 0));
  // Touch cannot hover: a tap over hidden controls only reveals them, and the
  // :hover it leaves on a tapped control must not keep them shown.
  let touch = false,
    tapRevealsControls = false;
  let audibleVolume = 1;
  let lastSubtitle: string | null = null;
  // Until the user picks one, the server chooses the subtitle for the audio that plays.
  let subtitleChosen = false;
  // Seconds the subtitles show later, for this playback only.
  let subtitleOffset = $state(0),
    subtitleSize = $state(1),
    // Styled tracks whose renderer failed, shown as WebVTT instead.
    unstyled = $state<string[]>([]);
  const shownSubtitle = $derived(
    active?.subtitles.find((track) => track.id === subtitle),
  );
  const styledSubtitle = $derived(
    shownSubtitle?.url &&
      ['ass', 'ssa'].includes(shownSubtitle.codec ?? '') &&
      !unstyled.includes(shownSubtitle.id)
      ? shownSubtitle
      : undefined,
  );
  $effect.pre(() => {
    const savedHeight = $appearance.player_height;
    if (canResize && !drag) resizedHeight = savedHeight;
  });
  const loading = $derived(!error && (busy || buffering));
  const controlsShown = $derived(
    controlsVisible || loading || !!error || controlFocused || !!optionMenu,
  );
  // The playback session whose playback `active` shows.
  let session: PlaybackSession | undefined,
    generation = 0;
  let audioContext: AudioContext | undefined,
    audioElement: HTMLVideoElement | undefined,
    gain: GainNode | undefined;
  const cueTimes = new WeakMap<TextTrackCue, { start: number; end: number }>();
  $effect(() => {
    if ($appearance.audio_volume > 0) audibleVolume = $appearance.audio_volume;
    if (player) {
      player.volume = volume;
      player.muted = muted;
    }
  });
  $effect(() => {
    if (!loading && !controlFocused && !optionMenu && !error) revealControls();
  });
  $effect(() => {
    if (!header || !controls || !touchDevice.current) return;
    const [top, bottom] = [header, controls];
    const measure = () =>
      (centerBounds = {
        top: top.offsetHeight - parseFloat(getComputedStyle(top).paddingBottom),
        bottom:
          bottom.offsetHeight - parseFloat(getComputedStyle(bottom).paddingTop),
      });
    const observer = new ResizeObserver(measure);
    observer.observe(top);
    observer.observe(bottom);
    return () => observer.disconnect();
  });
  function revealControls() {
    controlsVisible = true;
    clearTimeout(hideTimer);
    if (paused) return;
    hideTimer = setTimeout(() => {
      if (
        touch ||
        !container?.querySelector(
          '.player-header:hover, .player-controls:hover',
        )
      )
        controlsVisible = false;
    }, 2500);
  }
  function changeVolume(value: number) {
    if (deviceVolume) return;
    value = Math.max(0, Math.min(1, value));
    setMuted(false);
    player.volume = value;
    updateAppearance({ audio_volume: value });
  }
  function toggleMute() {
    if (deviceVolume) return;
    if ($appearance.audio_volume === 0) changeVolume(audibleVolume);
    else setMuted(!muted);
  }
  async function enterFullscreen(rotated = false) {
    const revision = ++fullscreenRevision;
    rotationFullscreen = rotated;
    if (rotated && !document.fullscreenEnabled) {
      viewportFullscreen = true;
      return;
    }
    try {
      await container.requestFullscreen();
      if (
        revision !== fullscreenRevision &&
        document.fullscreenElement === container
      )
        await document.exitFullscreen();
    } catch {
      if (
        touchDevice.current &&
        revision === fullscreenRevision &&
        container.isConnected
      )
        viewportFullscreen = true;
    }
    if (!rotated) revealControls();
  }
  async function exitFullscreen(rotated = false) {
    fullscreenRevision++;
    viewportFullscreen = false;
    if (document.fullscreenElement === container)
      await document.exitFullscreen().catch(() => {});
    rotationFullscreen = false;
    if (!rotated) revealControls();
  }
  async function toggleFullscreen() {
    if (viewportFullscreen || document.fullscreenElement === container)
      await exitFullscreen();
    else await enterFullscreen();
  }
  $effect(() => {
    if (
      viewportFullscreen &&
      container &&
      !container.matches(':popover-open')
    ) {
      container.showPopover();
      if (!rotationFullscreen) container.focus({ preventScroll: true });
    }
  });
  onMount(() => {
    const landscape = () =>
      screen.orientation
        ? screen.orientation.type.startsWith('landscape')
        : Math.abs(Number(window.orientation)) === 90;
    let previousLandscape = landscape();
    const rotate = () => {
      const next = landscape();
      const changed = next !== previousLandscape;
      previousLandscape = next;
      if (!touchDevice.current || music || !changed) return;
      if (next && !fullscreen) void enterFullscreen(true);
      else if (!next) void exitFullscreen(true);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || !viewportFullscreen) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      void exitFullscreen();
    };
    // Chromium lets only the Screen Orientation change event enter fullscreen
    // without a tap; the legacy orientationchange fires before it without that.
    const rotation: EventTarget = screen.orientation ?? window;
    const rotationEvent = screen.orientation ? 'change' : 'orientationchange';
    rotation.addEventListener(rotationEvent, rotate);
    window.addEventListener('keydown', escape, true);
    return () => {
      fullscreenRevision++;
      rotation.removeEventListener(rotationEvent, rotate);
      window.removeEventListener('keydown', escape, true);
    };
  });
  // The previous shape is kept while the next item loads; audio-only streams
  // have no dimensions and use the default video shape.
  function updateAspectRatio() {
    videoSide = Math.min(player.videoWidth, player.videoHeight);
    videoAspectRatio =
      player.videoWidth > 0 && player.videoHeight > 0
        ? player.videoWidth / player.videoHeight
        : 16 / 9;
  }
  function tapVideo(event: MouseEvent) {
    if (!touch) {
      if (event.target !== player || event.button !== 0) return;
      revealControls();
      if (event.detail === 2) {
        clearTimeout(clickTimer);
        // The OS may recognize a double-click after our single-click delay.
        if (paused !== pausedBeforeClick) void toggle();
        void toggleFullscreen();
      } else if (event.detail <= 1) {
        clearTimeout(clickTimer);
        pausedBeforeClick = paused;
        clickTimer = setTimeout(() => void toggle(), 350);
      }
      return;
    }
    if (
      isInteractiveTarget(event.target) ||
      (event.target instanceof Element && event.target.closest('[role="menu"]'))
    )
      return;

    const bounds = player.getBoundingClientRect();
    const fraction = (event.clientX - bounds.left) / bounds.width;
    const side = fraction < 1 / 3 ? -1 : fraction > 2 / 3 ? 1 : 0;
    const now = performance.now();
    const repeat = side && sideTap?.side === side && now - sideTap.time <= 300;
    sideTap = side ? { side, time: now } : undefined;
    if (repeat && active && !active.live) {
      revealControls();
      void seekByTap(side * 10);
    } else if (tapRevealsControls) {
      revealControls();
    } else {
      clearTimeout(hideTimer);
      controlsVisible = false;
    }
  }
  async function seekByTap(seconds: number) {
    if (!active || active.live) return;
    const pending = tapSeek?.revision === generation ? tapSeek : undefined;
    if (busy && !pending) return;
    const target = Math.max(
      0,
      Math.min(active.duration, (pending?.target ?? position) + seconds),
    );
    if (pending) {
      pending.target = target;
      return;
    }
    const request = {
      revision: generation,
      target,
      resume: holding || !player.paused,
    };
    tapSeek = request;
    try {
      while (tapSeek === request && request.revision === generation) {
        const target = request.target;
        await seek(target, request.resume);
        if (target === request.target) break;
      }
    } finally {
      if (tapSeek === request) tapSeek = undefined;
    }
  }
  function setSubtitle(value: string) {
    // A transcode burns a picture subtitle in, so changing one starts it again.
    const burned = (id: string) =>
      active?.subtitles.some((track) => track.id === id && !track.url);
    const restart = burned(value) || burned(subtitle);
    if (restart && busy) return;
    subtitleChosen = true;
    if (value === 'off') {
      if (subtitle && subtitle !== 'off') lastSubtitle = subtitle;
    } else {
      lastSubtitle = value;
    }
    subtitle = value;
    if (restart) void changeOptions();
    else selectSubtitle();
  }
  function shiftSubtitles(seconds: number) {
    if (!shownSubtitle?.url) return false;
    subtitleOffset = Math.round((subtitleOffset + seconds) * 10) / 10;
    selectSubtitle();
    return true;
  }
  let sizeSave: ReturnType<typeof setTimeout> | undefined;
  function resizeSubtitles(step: number) {
    const size = Math.max(0.5, Math.min(2, subtitleSize + step));
    subtitleSize = Math.round(size * 10) / 10;
    clearTimeout(sizeSave);
    sizeSave = setTimeout(async () => {
      try {
        const saved = await api<Preferences>('/playback/preferences');
        await api('/playback/preferences', 'PUT', {
          ...saved,
          subtitle_size: subtitleSize,
        });
      } catch {
        // The size still applies to this playback.
      }
    }, 500);
  }
  function toggleSubtitles() {
    const subtitles = active?.subtitles ?? [];
    if (!subtitles.length) return;
    if (subtitle !== 'off') {
      setSubtitle('off');
      return;
    }
    const selected = [lastSubtitle, active?.selected_subtitle]
      .filter((id): id is string => !!id && id !== 'off')
      .find((id) => subtitles.some((track) => track.id === id));
    // A picture subtitle would start a transcode; a text one shows at once.
    setSubtitle(
      selected ?? (subtitles.find((track) => track.url) ?? subtitles[0]).id,
    );
  }
  function changeSpeed(delta: number) {
    speed = Math.max(0.25, Math.min(2, Math.round((speed + delta) * 4) / 4));
    player.playbackRate = speed;
  }
  function parseFrameRate(value?: string) {
    if (!value) return undefined;
    const [numerator, denominator = '1'] = value.split('/');
    const rate = Number(numerator) / Number(denominator);
    return Number.isFinite(rate) && rate > 0 ? rate : undefined;
  }
  function frameRate() {
    const stream = active?.probe.streams?.find(
      (candidate) => candidate.codec_type === 'video',
    );
    return (
      parseFrameRate(stream?.avg_frame_rate) ??
      parseFrameRate(stream?.r_frame_rate) ??
      30
    );
  }
  function stepFrame(direction: -1 | 1) {
    if (!active || !active.video || active.live || busy || !player.paused)
      return;
    const upperBound = Number.isFinite(player.duration)
      ? player.duration
      : session!.mediaTime(active.duration);
    player.currentTime = Math.max(
      0,
      Math.min(upperBound, player.currentTime + direction / frameRate()),
    );
    position = Math.min(active.duration, session!.timeline(player.currentTime));
    void report('paused');
  }
  function seekBy(seconds: number) {
    if (!active || active.live || (busy && active.mode !== 'direct')) return;
    void seek(Math.max(0, Math.min(active.duration, position + seconds)));
  }
  function isInteractiveTarget(target: EventTarget | null) {
    return (
      target instanceof Element &&
      !!target.closest(
        'button, input, select, textarea, a, [contenteditable]:not([contenteditable="false"]), [role="menuitem"], [role="menuitemradio"]',
      )
    );
  }
  function handleShortcut(event: KeyboardEvent) {
    if (
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      isInteractiveTarget(event.target)
    )
      return;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    switch (key) {
      case ' ':
      case 'k':
        void toggle();
        break;
      case 'ArrowLeft':
        seekBy(-5);
        break;
      case 'ArrowRight':
        seekBy(5);
        break;
      case 'j':
        seekBy(-10);
        break;
      case 'l':
        seekBy(10);
        break;
      case 'ArrowUp':
        if (deviceVolume) return;
        changeVolume($appearance.audio_volume + 0.05);
        break;
      case 'ArrowDown':
        if (deviceVolume) return;
        changeVolume($appearance.audio_volume - 0.05);
        break;
      case 'm':
        if (deviceVolume) return;
        toggleMute();
        break;
      case 'f':
        void toggleFullscreen();
        break;
      case 'c':
        toggleSubtitles();
        break;
      case 'z':
        if (!shiftSubtitles(-0.1)) return;
        break;
      case 'x':
        if (!shiftSubtitles(0.1)) return;
        break;
      case '.':
        stepFrame(1);
        break;
      case ',':
        stepFrame(-1);
        break;
      case '>':
        changeSpeed(0.25);
        break;
      case '<':
        changeSpeed(-0.25);
        break;
      default:
        return;
    }
    event.preventDefault();
    revealControls();
  }
  function ready() {
    if (holding) {
      release();
      if (holding) return;
    }
    if (
      active &&
      !player.seeking &&
      player.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
    ) {
      buffering = false;
      if (session?.activity.setActive(!player.paused))
        void report(player.paused ? 'paused' : 'playing');
    }
  }
  // A seek into media that is not buffered yet waits for enough to continue,
  // instead of resuming and stalling again at the end of a long fragment.
  const resumeBuffer = 3;
  let holding = false;
  function bufferedAhead() {
    const at = player.currentTime;
    for (let index = 0; index < player.buffered.length; index++)
      if (
        player.buffered.start(index) <= at + 0.25 &&
        at < player.buffered.end(index)
      )
        return player.buffered.end(index) - at;
    return 0;
  }
  // The seek bar shows how far media is buffered from the playhead.
  let bufferedTo = $state(0);
  function updateBuffered() {
    if (session && player)
      bufferedTo = session.timeline(player.currentTime + bufferedAhead());
  }
  function mediaProgress() {
    updateBuffered();
    // Native media can receive bytes before it exposes a playable range.
    if (!session?.hls) stalledSince = undefined;
  }
  function fraction(at: number) {
    const duration = active?.duration ?? 0;
    return duration > 0 ? Math.max(0, Math.min(1, at / duration)) : 0;
  }
  function hold() {
    holding = true;
    buffering = true;
    player.pause();
  }
  function release() {
    if (!holding || !player || player.seeking) return;
    const ahead = bufferedAhead();
    const end = Number.isFinite(player.duration)
      ? player.duration
      : Number.POSITIVE_INFINITY;
    if (ahead < resumeBuffer && player.currentTime + ahead < end - 0.25) return;
    holding = false;
    void player.play().catch(() => {
      // Another seek interrupted this request and resumes when it can.
      if (holding) return;
      paused = true;
      ready();
    });
  }
  let stalledSince: number | undefined;
  let lastPlaybackTime = 0;
  let lastBufferedEnd = 0;
  let awaitingAutoplay = false;
  let reloadedAfterStall = false;
  const received = new WeakMap<object, number>();
  function receivingFragments() {
    const hls = session?.hls;
    if (!hls) return false;
    const { main, audio } = hls.inFlightFragments;
    let progress = false;
    for (const frag of [main.frag, audio?.frag]) {
      if (!frag) continue;
      const loaded = frag.stats.loaded;
      if (loaded > (received.get(frag) ?? 0)) progress = true;
      received.set(frag, loaded);
    }
    return progress;
  }
  const stallTimer = setInterval(() => {
    release();
    if (
      !active ||
      busy ||
      (player.paused && !holding && !awaitingAutoplay) ||
      error ||
      player.ended
    ) {
      stalledSince = undefined;
      lastPlaybackTime = player?.currentTime ?? 0;
      return;
    }
    const bufferedEnd = player.currentTime + bufferedAhead();
    const downloading = receivingFragments();
    if (
      downloading ||
      bufferedEnd > lastBufferedEnd ||
      player.currentTime !== lastPlaybackTime
    )
      stalledSince = undefined;
    lastBufferedEnd = bufferedEnd;
    lastPlaybackTime = player.currentTime;
    stalledSince ??= performance.now();
    if (performance.now() - stalledSince >= 30000) {
      if (!reloadedAfterStall && session) {
        const revision = generation;
        reloadedAfterStall = true;
        void session.attach(player, position, true).catch((e) => {
          if (generation === revision) error = String(e);
        });
        return;
      }
      error =
        'The stream stopped supplying media. Try seeking or reopening this item.';
      holding = false;
      player.pause();
    }
  }, 1000);
  let preparation = new AbortController();
  function waiting() {
    if (!active) return;
    buffering = true;
    if (session?.activity.setActive(false)) void report('paused');
  }
  // Progress reports keep the session alive.
  const heartbeat = new Heartbeat(() => {
    if (wake()) return;
    void report(paused || buffering ? 'paused' : 'playing');
  });
  let beatAt = Date.now();
  /**
   * A page frozen in the background, as phones freeze one, misses its
   * heartbeats: the server ends its session, and the video may not play again.
   * Playback opens again where it stopped, playing only if it was.
   */
  function wake(play = holding || !player?.paused) {
    const slept = Date.now() - beatAt >= sessionLifetime;
    beatAt = Date.now();
    if (!slept || busy || (!active && !error)) return false;
    void open(choice, true, play);
    return true;
  }
  onMount(() => {
    const visible = () => {
      if (document.visibilityState === 'visible') wake();
    };
    document.addEventListener('visibilitychange', visible);
    window.addEventListener('pageshow', visible);
    return () => {
      document.removeEventListener('visibilitychange', visible);
      window.removeEventListener('pageshow', visible);
    };
  });
  $effect(() => {
    const current = choice;
    untrack(() => void open(current));
  });
  let retryPosition: number | undefined;
  // The device copy that plays instead of the server's stream, when there is one.
  let copySession: SessionApi | undefined;
  // A retry plays on a new video element, in case the last one broke.
  let mediaElement = $state(0);
  async function open(current: MediaChoice, retry = false, autoplay = true) {
    if (!retry) retryPosition = undefined;
    else if (active) retryPosition = active.live ? 0 : position;
    container.focus({ preventScroll: true });
    preparation.abort();
    preparation = new AbortController();
    waitingTools = false;
    clearTimeout(clickTimer);
    sideTap = undefined;
    tapSeek = undefined;
    const revision = ++generation;
    busy = true;
    buffering = true;
    optionMenu = null;
    if (!retry) info = null;
    error = '';
    await stop();
    if (revision !== generation) return;
    if (retry) mediaElement++;
    position = retryPosition ?? 0;
    videoSide = 0;
    const pending = {
      signal: preparation.signal,
      waiting: (value: boolean) => {
        if (revision === generation) waitingTools = value;
      },
    };
    try {
      if (retry && info) {
        await start(retryPosition, revision, autoplay);
        return;
      }
      // A copy holds one edition; another one chosen plays from the server.
      const saved = deviceCopies.playable(current.id);
      const copy =
        !current.fileId || current.fileId === saved?.file_id
          ? saved
          : undefined;
      copySession = undefined;
      if (copy) {
        const preferences = await copyPreferences();
        if (revision !== generation) return;
        info = copyInfo(copy, preferences);
        copySession = copySessions(copy, preferences);
        quality = preferences.quality;
        audio = null;
        subtitle = '';
        subtitleChosen = false;
        subtitleOffset = 0;
        subtitleSize = preferences.subtitle_size ?? 1;
        unstyled = [];
        await start(undefined, revision);
        return;
      }
      if (current.resolveYoutube)
        await playbackRequest(
          () =>
            api('/online/youtube/resolve', 'POST', {
              video_id: current.id.slice('youtube:'.length),
            }),
          pending,
        );
      if (revision !== generation) return;
      const loaded = await playbackRequest(
        () => api<MediaInfo>(`/catalog/${current.id}/playback`),
        pending,
      );
      if (revision !== generation) return;
      info = loaded;
      quality = loaded.preferences.quality;
      audio = null;
      subtitle = '';
      subtitleChosen = false;
      subtitleOffset = 0;
      subtitleSize = loaded.preferences.subtitle_size ?? 1;
      unstyled = [];
      await start(undefined, revision);
    } catch (e) {
      if (revision === generation) error = String(e);
    } finally {
      if (revision === generation) busy = false;
    }
  }
  // The Player's side of each playback session.
  const sessionSetup: SessionSetup = {
    loadHls: () => Hls,
    // A transcode's playlist grows as it plays; it isn't a live stream to follow.
    hls: (playback) => ({
      ...(playback.live ? {} : { liveSyncDurationCount: 1000 }),
      maxLiveSyncPlaybackRate: 1,
    }),
    seekAtStart: true,
    abortableReports: true,
    hooks: {
      attaching(opened, autoplay) {
        buffering = true;
        stalledSince = undefined;
        lastBufferedEnd = 0;
        awaitingAutoplay = autoplay;
        holding = false;
        player.volume = volume;
        player.playbackRate = speed;
        if (!opened.playback.video) return connectAudio(opened.playback);
      },
      play() {
        awaitingAutoplay = false;
        const playing = active;
        void player.play().catch(() => {
          // A seek before playback starts interrupts this request; it resumes
          // when the seek has enough media.
          if (active === playing && !holding) {
            paused = true;
            ready();
          }
        });
      },
      buffered() {
        updateBuffered();
        release();
      },
      moved(opened) {
        active = opened.playback;
        selectSubtitle();
        position = opened.playback.position;
        reloadedAfterStall = false;
      },
      // A transcode that died, such as on a failed GPU, restarts once where it stopped.
      restart() {
        if (busy) return false;
        // A failed restart reports its own error.
        void seek(position);
        return true;
      },
      interrupted() {
        error = interrupted;
        player.pause();
      },
      refused(opened, e) {
        if (session !== opened) return;
        error = String(e);
        player?.pause();
      },
    },
  };
  async function start(at?: number, revision = generation, autoplay = true) {
    const opened = await PlaybackSession.open(
      {
        choice,
        options: {
          quality,
          audio,
          subtitle: subtitleChosen ? subtitle || null : null,
          capabilities: {
            ...capabilities(
              info?.sources.find(
                (s) => !choice.fileId || s.id === choice.fileId,
              )?.probe,
            ),
            burn_subtitles: true,
          },
        },
        at,
        preparation: {
          signal: preparation.signal,
          waiting: (value) => {
            if (revision === generation) waitingTools = value;
          },
        },
        orientation: $streamOrientation,
      },
      copySession ? { ...sessionSetup, api: copySession } : sessionSetup,
    );
    if (revision === generation && session) await stop();
    if (revision !== generation) {
      await opened.abandon();
      return;
    }
    const result = opened.playback;
    session = opened;
    active = result;
    if (result.qualities?.length && quality.endsWith('mbps')) quality = 'auto';
    position = result.position;
    subtitle = result.selected_subtitle ?? 'off';
    if (subtitle !== 'off') lastSubtitle = subtitle;
    await tick();
    if (revision !== generation || !player) return;
    reloadedAfterStall = false;
    await opened.attach(player, result.position, autoplay);
  }
  async function connectAudio(playback: Playback) {
    if (audioElement !== player) {
      await audioContext?.close();
      audioContext = new AudioContext();
      gain = audioContext.createGain();
      audioContext
        .createMediaElementSource(player)
        .connect(gain)
        .connect(audioContext.destination);
      audioElement = player;
    }
    gain!.gain.value = replayGain(playback.probe, playback.replay_gain);
    await audioContext?.resume();
  }
  function report(state: ProgressState) {
    return session?.report(state, position) ?? Promise.resolve();
  }
  async function stop() {
    const stopping = session;
    session = undefined;
    const stopped = stopping?.stop(position);
    active = null;
    paused = true;
    holding = false;
    bufferedTo = 0;
    if (player) {
      player.onloadedmetadata = null;
      player.pause();
      player.removeAttribute('src');
      player.load();
    }
    const closingAudio = audioContext?.close();
    audioContext = undefined;
    audioElement = undefined;
    await closingAudio;
    await stopped;
  }
  async function seek(at: number, resume?: boolean) {
    if (!session || session.playback.live) return;
    const shouldResume = resume ?? (holding || !player.paused);
    if (session.playback.mode === 'direct') {
      await session.seek(at);
      position = at;
      if (shouldResume && session.hls && bufferedAhead() < resumeBuffer) hold();
      await report(shouldResume ? 'playing' : 'paused');
      return;
    }
    if (busy) return;
    busy = true;
    error = '';
    const revision = generation;
    const sought = session;
    try {
      player.pause();
      const moved = await sought.seek(at, {
        autoplay: shouldResume,
        current: () => revision === generation && session === sought,
      });
      if (moved) await report(shouldResume ? 'playing' : 'paused');
    } catch (e) {
      if (revision === generation) error = String(e);
    } finally {
      if (revision === generation) busy = false;
    }
  }
  async function changeOptions() {
    const at = position;
    const autoplay = holding || !player.paused;
    const revision = generation;
    busy = true;
    error = '';
    try {
      player.pause();
      if (revision === generation) await start(at, revision, autoplay);
    } catch (e) {
      if (revision === generation) error = String(e);
    } finally {
      if (revision === generation) busy = false;
    }
  }
  function selectSubtitle() {
    if (!player) return;
    const shift = subtitleOffset - (active?.timeline_start ?? 0);
    for (const track of player.textTracks) {
      track.mode =
        track.id === subtitle && !styledSubtitle ? 'showing' : 'disabled';
      for (const cue of track.cues ?? []) {
        let original = cueTimes.get(cue);
        if (!original) {
          original = { start: cue.startTime, end: cue.endTime };
          cueTimes.set(cue, original);
        }
        cue.startTime = Math.max(0, original.start + shift);
        cue.endTime = Math.max(0, original.end + shift);
      }
    }
  }
  function update() {
    if (
      active &&
      session &&
      !busy &&
      player.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
    )
      position = Math.min(
        active.live ? Number.POSITIVE_INFINITY : active.duration,
        session.timeline(player.currentTime),
      );
    updateBuffered();
  }
  async function end() {
    session?.activity.setActive(false);
    if (active) {
      const revision = generation;
      if (!active.live) position = active.duration;
      await report('stopped');
      // The next episode may already be opening.
      if (revision !== generation) return;
      paused = true;
      ended?.();
    }
  }
  // Moving on to the next episode finishes this one, as reaching its end does.
  function playNext(next: MediaChoice) {
    if (active && !active.live) position = active.duration;
    advance?.(next);
  }
  onDestroy(() => {
    preparation.abort();
    generation++;
    heartbeat.stop();
    clearInterval(stallTimer);
    clearTimeout(clickTimer);
    clearTimeout(hideTimer);
    void stop();
  });
  async function toggle() {
    clearTimeout(clickTimer);
    if (!active || busy) return;
    if (holding) {
      // Pausing while a seek waits for media keeps playback paused.
      holding = false;
      paused = true;
      session?.activity.setActive(false);
      void report('paused');
      return;
    }
    const revision = generation;
    const shown = active;
    if (active && !active.live && position >= active.duration - 0.1) {
      busy = true;
      try {
        await stop();
        if (revision === generation) await start(0, revision);
      } catch (e) {
        if (revision === generation) error = String(e);
      } finally {
        if (revision === generation) busy = false;
      }
      return;
    }
    if (!player.paused) {
      player.pause();
      return;
    }
    if (wake(true)) return;
    await audioContext?.resume();
    if (revision !== generation || active !== shown) return;
    const buffered = Array.from(
      { length: player.buffered.length },
      (_, i) =>
        player.currentTime >= player.buffered.start(i) &&
        player.currentTime < player.buffered.end(i),
    );
    const firstFragment = session?.hls?.latestLevelDetails?.fragments[0];
    const expired = firstFragment && player.currentTime < firstFragment.start;
    if (
      active.mode !== 'direct' &&
      !active.live &&
      expired &&
      !buffered.some(Boolean)
    )
      await seek(position, true);
    else await player.play().catch((e) => (error = String(e)));
  }
</script>

<svelte:document
  onfullscreenchange={() =>
    (nativeFullscreen = document.fullscreenElement === container)}
/>
<svelte:window
  bind:innerHeight={viewportHeight}
  onkeydown={(event) => {
    if (!container?.contains(event.target as Node | null)) return;
    revealControls();
    handleShortcut(event);
  }}
/>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions (The region delegates surface taps. Keyboard users reveal the controls by focusing them and activate native buttons.) -->
<section
  id={playerId}
  popover={viewportFullscreen ? 'manual' : undefined}
  data-sidebar-resize={canResize ? 'xy' : undefined}
  data-sidebar-resize-origin={canResize ? '' : undefined}
  bind:this={container}
  bind:clientHeight={playerHeight}
  style:--player-height={`${playerHeight}px`}
  style:height={compactViewport.current ||
  fullscreen ||
  boundedHeight === undefined
    ? undefined
    : `${boundedHeight}px`}
  style:aspect-ratio={compactViewport.current && !fullscreen
    ? touchDevice.current
      ? // Wider pictures letterbox so the center play button fits.
        Math.min(videoAspectRatio, 16 / 9)
      : videoAspectRatio
    : undefined}
  style:max-height={compactViewport.current && !fullscreen
    ? '60dvh'
    : undefined}
  transition:playerReveal|global
  onoutrostart={() => {
    preparation.abort();
    generation++;
    fullscreenRevision++;
    clearTimeout(clickTimer);
    sideTap = undefined;
    tapSeek = undefined;
    player?.pause();
  }}
  class={twMerge([
    'player relative isolate aspect-video min-h-[210px] theme-dark w-full overflow-hidden bg-black text-foreground @container/player compact:min-h-0 compact:max-h-none fullscreen:m-0 fullscreen:aspect-auto fullscreen:h-full fullscreen:max-h-none fullscreen:w-full',
    resizable ? 'm-0' : 'mb-7',
    fullscreen && 'outline-none',
    !controlsShown && 'controls-hidden cursor-none',
    boundedHeight === undefined ? 'max-h-[60vh]' : 'max-h-[calc(100dvh-120px)]',
    viewportFullscreen &&
      'fixed inset-0 z-[100] m-0 aspect-auto h-dvh max-h-none w-screen border-0 p-0',
  ])}
  aria-label="Media player"
  tabindex="-1"
  onpointermove={(event) => {
    touch = event.pointerType !== 'mouse';
    if (!touch) revealControls();
  }}
  onpointerdown={(event) => {
    touch = event.pointerType !== 'mouse';
    tapRevealsControls = touch && !controlsShown;
    controlFocused = false;
    const interactive = isInteractiveTarget(event.target);
    if (interactive || !touch) sideTap = undefined;
    if (event.button === 0 && !interactive)
      container.focus({ preventScroll: true });
    if (!touch || interactive) revealControls();
  }}
  onclick={tapVideo}
  onfocusin={(event) => {
    if ((rotationFullscreen || touch) && event.target === container) return;
    controlFocused =
      event.target !== container &&
      event.target instanceof HTMLElement &&
      event.target.matches(':focus-visible');
    revealControls();
  }}
  onfocusout={(event) => {
    if (!container.contains(event.relatedTarget as Node | null))
      controlFocused = false;
  }}
>
  {#key mediaElement}<video
      class="block h-full w-full touch-manipulation object-contain [&::cue]:[font-size:calc(var(--subtitle-size)*100%)]"
      style:--subtitle-size={subtitleSize}
      data-sidebar-resize="video"
      bind:this={player}
      playsinline
      ontimeupdate={update}
      onprogress={mediaProgress}
      onloadstart={waiting}
      onwaiting={waiting}
      onseeking={waiting}
      onseeked={ready}
      onloadeddata={ready}
      onloadedmetadata={updateAspectRatio}
      onresize={updateAspectRatio}
      oncanplay={ready}
      onplaying={ready}
      onplay={() => {
        paused = false;
        ready();
      }}
      onpause={() => {
        if (holding) return;
        session?.activity.setActive(false);
        paused = true;
        void report('paused');
      }}
      onended={() => void end()}
      onerror={() => {
        if (active)
          error =
            'Unable to play this media. Select Auto quality to transcode it.';
      }}
    >
      {#each active?.subtitles ?? [] as track (track.id)}
        {#if track.url}<track
            id={track.id}
            src={mediaUrl(track.url)}
            kind="subtitles"
            srclang={track.language || 'und'}
            label={track.title || track.language || 'Subtitles'}
            onload={selectSubtitle}
          />{/if}
      {/each}
    </video>{/key}
  {#if active && styledSubtitle?.url}
    {@const track = styledSubtitle.id}
    {#key track}<StyledSubtitles
        video={player}
        url={`${styledSubtitle.url}${styledSubtitle.url.includes('?') ? '&' : '?'}format=ass`}
        fonts={active.fonts ?? []}
        offset={active.timeline_start - subtitleOffset}
        size={subtitleSize}
        failed={() => {
          unstyled = [...unstyled, track];
          selectSubtitle();
        }}
      />{/key}
  {/if}

  <div
    bind:this={header}
    class={[
      'player-header absolute inset-x-0 top-0 z-[2] flex items-center gap-4 bg-[linear-gradient(color-mix(in_srgb,var(--background)_40%,transparent),color-mix(in_srgb,var(--background)_10%,transparent)_60%,transparent)] px-4 pt-3 pb-9 transition-opacity duration-(--animation-duration) ease-[ease] motion-reduce:transition-none max-[600px]:px-2 max-[600px]:pt-2 max-[600px]:pb-7',
      controlsShown
        ? 'touch:pointer-events-none touch:*:pointer-events-auto'
        : 'pointer-events-none opacity-0',
    ]}
  >
    <h2
      class="m-0 min-w-0 flex-1 overflow-hidden text-[15px] font-[550] text-ellipsis whitespace-nowrap [text-shadow:0_0_2px_var(--background),0_0_6px_var(--background)] max-[600px]:text-[13px]"
      data-sidebar-resize="xy-pos"
      title={choice.title}
    >
      {choice.title}
    </h2>
    <Button
      size="icon"
      variant="player"
      data-sidebar-resize="xy-pos"
      class="player-button shrink-0"
      aria-label="Close player"
      title="Close player"
      onclick={closed}
    >
      <X size={20} />
    </Button>
  </div>

  {#if error}
    <div
      class={[
        'player-status pointer-events-none absolute z-[3] flex items-center justify-center gap-3 text-center [text-shadow:0_1px_4px_#000]',
        playerHeight < 240
          ? 'inset-[38px_8px_64px]'
          : 'inset-[68px_20px_92px] flex-col',
      ]}
      data-sidebar-resize="xy"
      data-sidebar-resize-origin
      role="alert"
    >
      {#if playerHeight >= 240}
        <span class="inline-flex" data-sidebar-resize="xy-pos"
          ><AlertCircle size={28} /></span
        >
      {/if}
      <p
        class="m-0 max-w-120 wrap-anywhere text-[13px]"
        data-sidebar-resize="xy-pos"
      >
        {error}
      </p>
      <button
        class="retry-button shrink-0 focus-visible:outline-2 focus-visible:outline-offset-2 pointer-events-auto border border-line-strong bg-surface-strong px-3 py-1.5 text-foreground [text-shadow:none]"
        data-sidebar-resize="xy-pos"
        onclick={() => void open(choice, true)}>Retry playback</button
      >
    </div>
  {:else if loading}
    <div
      class="player-status pointer-events-none absolute inset-[68px_20px_92px] flex flex-col items-center justify-center gap-3 text-center [text-shadow:0_1px_4px_#000]"
      data-sidebar-resize="xy"
      data-sidebar-resize-origin
      role="status"
    >
      <span class="inline-flex" data-sidebar-resize="xy-pos"
        ><span
          class="loading-spinner inline-flex animate-spin text-accent motion-reduce:animate-none"
          ><LoaderCircle size={36} /></span
        ></span
      >
      <p
        class="m-0 max-w-120 wrap-anywhere text-[13px]"
        data-sidebar-resize="xy-pos"
      >
        {waitingTools
          ? 'Waiting for playback tools…'
          : busy
            ? 'Preparing playback…'
            : 'Buffering…'}
      </p>
    </div>
  {:else if touchDevice.current && active && playerHeight - centerBounds.top - centerBounds.bottom >= 48}
    <!-- A larger touch target for the Play/Pause control in the bar, which assistive technology already reaches. It fits between the header and control rows, beneath prompts and menus. -->
    <div
      class="pointer-events-none absolute inset-x-0 flex items-center justify-center py-1"
      style:top={`${centerBounds.top}px`}
      style:bottom={`${centerBounds.bottom}px`}
      data-sidebar-resize="xy"
      data-sidebar-resize-origin
    >
      <Button
        size="icon"
        variant="player"
        data-sidebar-resize="xy-pos"
        class={`center-playback aspect-square size-auto h-full max-h-16 rounded-full bg-background/45 transition-opacity duration-(--animation-duration) ease-[ease] motion-reduce:transition-none [&_svg]:size-1/2 ${controlsShown ? 'pointer-events-auto' : 'opacity-0'}`}
        aria-hidden="true"
        tabindex={-1}
        onclick={() => void toggle()}
      >
        {#if paused}<Play fill="currentColor" />{:else}<Pause
            fill="currentColor"
          />{/if}
      </Button>
    </div>
  {/if}

  {#if active?.file_id && active.generation}
    <div
      class="segment-prompt absolute right-4 bottom-[110px]"
      data-sidebar-resize="xy-pos"
    >
      <SegmentSkip
        mediaId={choice.id}
        fileId={active.file_id}
        generation={active.generation}
        {position}
        {paused}
        busy={busy || buffering}
        {seek}
        duration={active.duration}
        advance={advance && choice.kind === 'episode' ? playNext : undefined}
        autoplay={info?.preferences.autoplay !== false}
      />
    </div>
  {/if}

  <div
    bind:this={controls}
    class={[
      'player-controls absolute inset-x-0 bottom-0 z-[2] bg-[linear-gradient(transparent,color-mix(in_srgb,var(--background)_12%,transparent)_40%,color-mix(in_srgb,var(--background)_45%,transparent))] px-4 pt-[30px] pb-2.5 transition-opacity duration-(--animation-duration) ease-[ease] motion-reduce:transition-none max-[600px]:px-2 max-[600px]:pt-6 max-[600px]:pb-1.5',
      controlsShown
        ? 'touch:pointer-events-none touch:*:pointer-events-auto'
        : 'pointer-events-none opacity-0',
    ]}
  >
    {#if !active?.live}
      <SeekRange
        class="seek player-range w-full focus-visible:outline-2 focus-visible:outline-offset-2"
        style={`--range-fill:${fraction(scrub ?? position)};--range-buffer:${fraction(bufferedTo)};--range-marks:${chapterGaps}`}
        data-sidebar-resize="xy"
        aria-label="Playback position"
        aria-valuetext={`${time(scrub ?? position)} of ${time(active?.duration ?? 0)}${heldChapter >= 0 ? `, ${chapterTitle(chapters, heldChapter)}` : ''}`}
        min="0"
        max={active?.duration || 1}
        step="0.1"
        {position}
        bind:scrub
        preview={active?.trickplay}
        disabled={busy || !active}
        onseek={(to) => void seek(to)}
      />
    {/if}
    <div
      class="control-row mt-[3px] flex items-center gap-2 max-[600px]:gap-0.5"
    >
      <Button
        size="icon"
        variant="player"
        data-sidebar-resize="xy-pos"
        class="player-button shrink-0 touch:size-11"
        aria-label={paused ? 'Play' : 'Pause'}
        title={paused ? 'Play' : 'Pause'}
        disabled={busy || !active}
        onclick={() => void toggle()}
      >
        {#if paused}<Play size={20} fill="currentColor" />{:else}<Pause
            size={20}
            fill="currentColor"
          />{/if}
      </Button>
      {#if !deviceVolume}<div
          class="volume-controls flex items-center gap-2 max-[600px]:gap-0.5"
          data-sidebar-resize="xy-pos"
        >
          <Button
            size="icon"
            variant="player"
            class="player-button shrink-0"
            aria-label={muted || $appearance.audio_volume === 0
              ? 'Unmute'
              : 'Mute'}
            title={muted || $appearance.audio_volume === 0 ? 'Unmute' : 'Mute'}
            onclick={toggleMute}
          >
            {#if muted || $appearance.audio_volume === 0}<VolumeX
                size={20}
              />{:else}<Volume2 size={20} />{/if}
          </Button>
          <input
            class="player-volume-range player-range w-[76px] focus-visible:outline-2 focus-visible:outline-offset-2 player-small:hidden max-[600px]:w-10"
            style:--range-fill={muted ? 0 : $appearance.audio_volume}
            aria-label="Playback volume"
            type="range"
            min="0"
            max="1"
            step="0.01"
            value={muted ? 0 : $appearance.audio_volume}
            oninput={(event) => changeVolume(Number(event.currentTarget.value))}
          />
        </div>{/if}
      <div
        class="playback-details ml-2 grid min-w-0 gap-0.5 [text-shadow:0_0_2px_var(--background),0_0_6px_var(--background)] max-[600px]:ml-1"
        data-sidebar-resize="xy-pos"
      >
        <span
          class="playback-time inline-flex min-w-0 items-center gap-[7px] text-xs whitespace-nowrap tabular-nums max-[600px]:text-[11px]"
          aria-live="off"
        >
          {#if active?.live}<span
              class="live-dot size-1.5 rounded-full bg-accent"
            ></span>Live{:else}{time(position)} / {time(
              active?.duration ?? 0,
            )}{#if chapter >= 0}<span class="playback-chapter min-w-0 truncate"
                >· {chapterTitle(chapters, chapter)}</span
              >{/if}{/if}
        </span>
        {#if active}<span
            class="playback-mode truncate text-[10px] font-[650] tracking-[0.12em] text-muted uppercase player-small:hidden"
            title={active.conversion_reason ?? undefined}
            >{deliveredQuality ? `${deliveredQuality} · ` : ''}{active.local
              ? 'On this device'
              : active.mode === 'direct'
                ? 'Direct play'
                : active.mode === 'remux'
                  ? 'Remuxed'
                  : active.encoding?.video !== false
                    ? 'Video transcoded'
                    : 'Audio transcoded'}{info?.watched
              ? ' · Watched'
              : ''}</span
          >{/if}
      </div>
      <div class="control-spacer flex-1"></div>
      <div
        class="player-options flex shrink-0 gap-0.5"
        data-sidebar-resize="xy-pos"
        role="group"
        aria-label="Playback settings"
      >
        {#if active?.orientation}{@const next =
            active.orientation === 'vertical'
              ? 'horizontal'
              : 'vertical'}<Button
            size="icon"
            variant="player"
            aria-label={`Switch to ${next}`}
            title={`Switch to ${next}`}
            disabled={busy}
            onclick={() => {
              streamOrientation.set(next);
              void changeOptions();
            }}
          >
            {#if next === 'vertical'}<RectangleVertical
                size={20}
              />{:else}<RectangleHorizontal size={20} />{/if}
          </Button>{/if}
        {#if chapters.length}<PlayerOption
            label="Chapters"
            value={String(chapter)}
            options={chapters.map((item, index) => ({
              value: String(index),
              label: `${time(item.start)} · ${chapterTitle(chapters, index)}`,
            }))}
            disabled={busy || !active}
            open={optionMenu === 'chapters'}
            setOpen={(open) => (optionMenu = open ? 'chapters' : null)}
            select={(value) => void seek(chapters[Number(value)].start)}
          >
            {#snippet icon()}<ListVideo size={20} />{/snippet}
          </PlayerOption>{/if}
        <!-- A device copy is one file, with the quality and audio it was saved with. -->
        {#if !active?.local}
          <PlayerOption
            label="Quality"
            value={menuQuality}
            options={qualityOptions(
              active,
              info,
              menuQuality,
              deliveredQuality,
            )}
            disabled={busy || !active}
            open={optionMenu === 'quality'}
            setOpen={(open) => (optionMenu = open ? 'quality' : null)}
            select={(value) => {
              quality = value;
              void changeOptions();
            }}
          >
            {#snippet icon()}<Settings2 size={20} />{/snippet}
          </PlayerOption>
          <PlayerOption
            label="Audio"
            value={audio === null ? 'default' : String(audio)}
            options={[
              { value: 'default', label: 'Default' },
              ...(
                active?.tracks.filter((track) => track.kind === 'audio') ?? []
              ).map((track) => ({
                value: String(track.index),
                label:
                  `${track.language ?? ''} ${track.title ?? ''} (${track.codec})`.trim(),
              })),
            ]}
            disabled={busy || !active}
            open={optionMenu === 'audio'}
            setOpen={(open) => (optionMenu = open ? 'audio' : null)}
            select={(value) => {
              audio = value === 'default' ? null : Number(value);
              void changeOptions();
            }}
          >
            {#snippet icon()}<AudioLines size={20} />{/snippet}
          </PlayerOption>
        {/if}
        <PlayerOption
          label="Subtitles"
          value={subtitle}
          options={[
            { value: 'off', label: 'Off' },
            ...(active?.subtitles ?? []).map((track) => {
              const label =
                `${track.language ?? ''} ${track.title ?? ''}`.trim() ||
                'Subtitles';
              return {
                value: track.id,
                label:
                  track.forced && !/forced/i.test(label)
                    ? `${label} (Forced)`
                    : label,
              };
            }),
          ]}
          steppers={shownSubtitle?.url
            ? [
                {
                  label: 'Offset',
                  value: `${subtitleOffset > 0 ? '+' : ''}${subtitleOffset.toFixed(1)} s`,
                  less: 'Show subtitles earlier',
                  more: 'Show subtitles later',
                  step: (direction) => shiftSubtitles(direction / 10),
                },
                {
                  label: 'Size',
                  value: `${Math.round(subtitleSize * 100)}%`,
                  less: 'Smaller subtitles',
                  more: 'Larger subtitles',
                  step: (direction) => resizeSubtitles(direction / 10),
                },
              ]
            : []}
          disabled={busy || !active}
          open={optionMenu === 'subtitles'}
          setOpen={(open) => (optionMenu = open ? 'subtitles' : null)}
          select={setSubtitle}
        >
          {#snippet icon()}<Captions size={20} />{/snippet}
        </PlayerOption>
      </div>
      <Button
        size="icon"
        variant="player"
        class="player-button shrink-0"
        data-sidebar-resize="xy-pos"
        aria-label={fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
        title={fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
        onclick={() => void toggleFullscreen()}
      >
        {#if fullscreen}<Minimize size={20} />{:else}<Maximize size={20} />{/if}
      </Button>
    </div>
  </div>
</section>

{#if canResize && !fullscreen}
  <div
    role="slider"
    tabindex="0"
    aria-label="Resize player height"
    aria-orientation="vertical"
    data-sidebar-resize="xy"
    aria-controls={playerId}
    aria-valuemin={minimumHeight}
    aria-valuemax={maximumHeight}
    aria-valuenow={Math.round(playerHeight)}
    aria-valuetext={`${Math.round(playerHeight)} pixels`}
    title="Drag to resize; use arrow keys or double-click to reset"
    transition:playerHandleReveal|global
    class="player-resize-handle group flex h-2 w-full touch-none cursor-row-resize items-center justify-center bg-surface hover:bg-accent-soft focus-visible:bg-accent-soft focus-visible:-outline-offset-2"
    onpointerdown={(event) => {
      if (event.button !== 0 || !event.isPrimary) return;
      event.preventDefault();
      drag = {
        pointer: event.pointerId,
        y: event.clientY,
        height: playerHeight,
      };
      event.currentTarget.setPointerCapture(event.pointerId);
    }}
    onpointermove={(event) => {
      if (drag?.pointer === event.pointerId)
        resizeBy(drag.height + event.clientY - drag.y);
    }}
    onpointerup={(event) => {
      if (drag?.pointer === event.pointerId) {
        finishResize();
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    }}
    onlostpointercapture={finishResize}
    onpointercancel={finishResize}
    ondblclick={resetHeight}
    onkeydown={(event) => {
      const step = event.shiftKey ? 50 : 10;
      if (event.key === 'ArrowUp') resizeBy(playerHeight - step, true);
      else if (event.key === 'ArrowDown') resizeBy(playerHeight + step, true);
      else if (event.key === 'Home') resizeBy(minimumHeight, true);
      else if (event.key === 'End') resizeBy(maximumHeight, true);
      else if (event.key === 'Enter') resetHeight();
      else return;
      event.preventDefault();
    }}
  >
    <span
      class="h-0.5 w-12 rounded-full bg-line-strong group-hover:bg-accent group-focus-visible:bg-accent"
    ></span>
  </div>
{/if}
