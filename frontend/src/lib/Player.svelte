<script lang="ts">
  import Button from './ui/Button.svelte';
  import SeekRange from './SeekRange.svelte';
  import { twMerge } from 'tailwind-merge';
  import { onDestroy, onMount, untrack } from 'svelte';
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
  import CenterPlaybackIcon from './CenterPlaybackIcon.svelte';
  import PausedIndicator from './PausedIndicator.svelte';
  import PlayerOption from './PlayerOption.svelte';
  import { pageKeepsKey } from './player-shortcuts';
  import StyledSubtitles from './StyledSubtitles.svelte';
  import { chapterAt, chapterMarks, chapterTitle } from './chapters';
  import { playerHandleReveal, playerReveal } from './player-reveal';
  import {
    appearance,
    streamOrientation,
    updateAppearance,
    videoMuted,
  } from './appearance';
  import { compactViewport, touchDevice } from './responsive';
  import {
    qualityOptions,
    mediaUrl,
    time,
    shortSide,
    type MediaChoice,
  } from './playback';
  import { VideoEngine } from './video-engine.svelte';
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
  const engine = new VideoEngine({
    loadHls: () => Hls,
    orientation: () => $streamOrientation,
    opening() {
      container.focus({ preventScroll: true });
      clearTimeout(clickTimer);
      sideTap = undefined;
      optionMenu = null;
      videoSide = 0;
    },
    ended: () => ended?.(),
  });
  const { subtitles } = engine;
  const active = $derived(engine.playback);
  const player = $derived(engine.element);
  const canResize = $derived(resizable && !compactViewport.current);
  let videoAspectRatio = $state(16 / 9);
  let videoSide = $state(0);
  const deliveredQuality = $derived.by(() => {
    if (!active?.video) return undefined;
    if (active.quality) return active.quality;
    const stream = active.probe.streams?.find((s) => s.codec_type === 'video');
    const side = videoSide || shortSide(stream);
    const fps = engine.frameRate;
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
  let container = $state<HTMLElement>() as HTMLElement;
  let header = $state<HTMLElement>(),
    controls = $state<HTMLElement>();
  // The picture between the header and control rows, without their gradients.
  let centerBounds = $state({ top: 0, bottom: 0 });
  let controlsVisible = $state(true),
    controlFocused = $state(false),
    optionMenu = $state<string | null>(null),
    playerHeight = $state(0),
    nativeFullscreen = $state(false),
    viewportFullscreen = $state(false);
  // An orientation can fall short of the quality asked for. The request stays
  // as it was, so switching back restores it, and the menu marks what plays.
  const menuQuality = $derived(
    engine.quality === 'auto' ||
      !active?.qualities?.length ||
      active.qualities.some((item) => item.value === engine.quality)
      ? engine.quality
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
  // The held seek-bar value while dragging, for the labels that follow it.
  let scrub = $state<number | null>(null);
  const chapters = $derived(active?.chapters ?? []);
  const chapter = $derived(chapterAt(chapters, engine.position));
  const heldChapter = $derived(chapterAt(chapters, scrub ?? engine.position));
  const chapterGaps = $derived(chapterMarks(chapters, active?.duration ?? 0));
  // Touch cannot hover: a tap over hidden controls only reveals them, and the
  // :hover it leaves on a tapped control must not keep them shown.
  let touch = false,
    tapRevealsControls = false;
  // :focus-visible turns on at the first key press after a click, so it cannot
  // tell whether the keyboard brought focus here.
  let pointerLast = false,
    keyboardFocus = false;
  let audibleVolume = 1;
  $effect.pre(() => {
    const savedHeight = $appearance.player_height;
    if (canResize && !drag) resizedHeight = savedHeight;
  });
  const controlsShown = $derived(
    controlsVisible ||
      engine.loading ||
      !!engine.error ||
      controlFocused ||
      !!optionMenu,
  );
  $effect(() => {
    if ($appearance.audio_volume > 0) audibleVolume = $appearance.audio_volume;
    if (player) {
      player.volume = volume;
      player.muted = muted;
    }
  });
  $effect(() => {
    if (!engine.loading && !controlFocused && !optionMenu && !engine.error)
      revealControls();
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
    if (engine.paused) return;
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
    if (player) player.volume = value;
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
    else {
      // Keys must not reach a control hidden behind the picture.
      if (!container.contains(document.activeElement))
        container.focus({ preventScroll: true });
      await enterFullscreen();
    }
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
  function updateAspectRatio({
    currentTarget: video,
  }: {
    currentTarget: HTMLVideoElement;
  }) {
    videoSide = Math.min(video.videoWidth, video.videoHeight);
    videoAspectRatio =
      video.videoWidth > 0 && video.videoHeight > 0
        ? video.videoWidth / video.videoHeight
        : 16 / 9;
  }
  function toggle() {
    clearTimeout(clickTimer);
    void engine.toggle();
  }
  function tapVideo(event: MouseEvent) {
    if (!player) return;
    if (!touch) {
      if (event.target !== player || event.button !== 0) return;
      revealControls();
      if (event.detail === 2) {
        clearTimeout(clickTimer);
        // The OS may recognize a double-click after our single-click delay.
        if (engine.paused !== pausedBeforeClick) toggle();
        void toggleFullscreen();
      } else if (event.detail <= 1) {
        clearTimeout(clickTimer);
        pausedBeforeClick = engine.paused;
        clickTimer = setTimeout(toggle, 350);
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
      void engine.nudge(side * 10);
    } else if (tapRevealsControls) {
      revealControls();
    } else {
      clearTimeout(hideTimer);
      controlsVisible = false;
    }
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
    if (pageKeepsKey(event, container, keyboardFocus)) return;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    switch (key) {
      case ' ':
      case 'k':
        toggle();
        break;
      case 'ArrowLeft':
        engine.seekBy(-5);
        break;
      case 'ArrowRight':
        engine.seekBy(5);
        break;
      case 'j':
        engine.seekBy(-10);
        break;
      case 'l':
        engine.seekBy(10);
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
        engine.toggleSubtitles();
        break;
      case 'z':
        if (!engine.shiftSubtitles(-0.1)) return;
        break;
      case 'x':
        if (!engine.shiftSubtitles(0.1)) return;
        break;
      case '.':
        engine.stepFrame(1);
        break;
      case ',':
        engine.stepFrame(-1);
        break;
      case '>':
        engine.changeSpeed(0.25);
        break;
      case '<':
        engine.changeSpeed(-0.25);
        break;
      default:
        return;
    }
    event.preventDefault();
    revealControls();
  }
  function fraction(at: number) {
    const duration = active?.duration ?? 0;
    return duration > 0 ? Math.max(0, Math.min(1, at / duration)) : 0;
  }
  $effect(() => {
    const current = choice;
    untrack(() => void engine.open(current));
  });
  // Moving on to the next episode finishes this one, as reaching its end does.
  function playNext(next: MediaChoice) {
    engine.finish();
    advance?.(next);
  }
  onDestroy(() => {
    clearTimeout(clickTimer);
    clearTimeout(hideTimer);
    engine.close();
  });
</script>

<svelte:document
  onfullscreenchange={() =>
    (nativeFullscreen = document.fullscreenElement === container)}
/>
<svelte:window
  bind:innerHeight={viewportHeight}
  onpointerdowncapture={() => {
    pointerLast = true;
    keyboardFocus = false;
  }}
  onfocusincapture={() => (keyboardFocus = !pointerLast)}
  onkeydowncapture={(event) => {
    pointerLast = false;
    if (event.key !== ' ' || !container) return;
    // A menu button would open its menu before the key reached the window.
    handleShortcut(event);
    if (event.defaultPrevented) event.stopPropagation();
  }}
  onkeydown={(event) => {
    if (!container) return;
    if (container.contains(event.target as Node | null)) revealControls();
    if (event.key !== ' ') handleShortcut(event);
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
    engine.leave();
    fullscreenRevision++;
    clearTimeout(clickTimer);
    sideTap = undefined;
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
  {#key engine.elementKey}<video
      class="block h-full w-full touch-manipulation object-contain [&::cue]:[font-size:calc(var(--subtitle-size)*100%)]"
      style:--subtitle-size={subtitles.size}
      data-sidebar-resize="video"
      {@attach engine.attach}
      playsinline
      onloadedmetadata={updateAspectRatio}
      onresize={updateAspectRatio}
    >
      {#each active?.subtitles ?? [] as track (track.id)}
        {#if track.url}<track
            id={track.id}
            src={mediaUrl(track.url)}
            kind="subtitles"
            srclang={track.language || 'und'}
            label={track.title || track.language || 'Subtitles'}
            onload={engine.showSubtitles}
          />{/if}
      {/each}
    </video>{/key}
  {#if active && player && subtitles.styled?.url}
    {@const { id, url } = subtitles.styled}
    {#key id}<StyledSubtitles
        video={player}
        url={`${url}${url.includes('?') ? '&' : '?'}format=ass`}
        fonts={active.fonts ?? []}
        offset={active.timeline_start - subtitles.offset}
        size={subtitles.size}
        failed={() => {
          subtitles.unstyle(id);
          engine.showSubtitles();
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

  {#if engine.error}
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
        {engine.error}
      </p>
      <button
        class="retry-button shrink-0 focus-visible:outline-2 focus-visible:outline-offset-2 pointer-events-auto border border-line-strong bg-surface-strong px-3 py-1.5 text-foreground [text-shadow:none]"
        data-sidebar-resize="xy-pos"
        onclick={() => void engine.retry()}>Retry playback</button
      >
    </div>
  {:else if engine.loading}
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
        {engine.waitingTools
          ? 'Waiting for playback tools…'
          : engine.busy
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
        class={`center-playback aspect-square size-auto h-full max-h-16 transition-opacity duration-(--animation-duration) ease-[ease] motion-reduce:transition-none [&_svg]:size-3/4 ${controlsShown ? 'pointer-events-auto' : 'opacity-0'}`}
        aria-hidden="true"
        tabindex={-1}
        onclick={toggle}
      >
        <CenterPlaybackIcon icon={engine.paused ? 'play' : 'pause'} />
      </Button>
    </div>
  {:else if !touchDevice.current && active}
    <PausedIndicator paused={engine.paused} />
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
        position={engine.position}
        paused={engine.paused}
        busy={engine.busy || engine.buffering}
        seek={(at) => engine.seek(at)}
        duration={active.duration}
        advance={advance && choice.kind === 'episode' ? playNext : undefined}
        autoplay={engine.info?.preferences.autoplay !== false}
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
        style={`--range-fill:${fraction(scrub ?? engine.position)};--range-buffer:${fraction(engine.bufferedTo)};--range-marks:${chapterGaps}`}
        data-sidebar-resize="xy"
        aria-label="Playback position"
        aria-valuetext={`${time(scrub ?? engine.position)} of ${time(active?.duration ?? 0)}${heldChapter >= 0 ? `, ${chapterTitle(chapters, heldChapter)}` : ''}`}
        min="0"
        max={active?.duration || 1}
        step="0.1"
        position={engine.position}
        bind:scrub
        preview={active?.trickplay}
        disabled={engine.busy || !active}
        onseek={(to) => void engine.seek(to)}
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
        aria-label={engine.paused ? 'Play' : 'Pause'}
        title={engine.paused ? 'Play' : 'Pause'}
        disabled={engine.busy || !active}
        onclick={toggle}
      >
        {#if engine.paused}<Play size={20} fill="currentColor" />{:else}<Pause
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
            ></span>Live{:else}{time(engine.position)} / {time(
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
                    : 'Audio transcoded'}{engine.info?.watched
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
            disabled={engine.busy}
            onclick={() => {
              streamOrientation.set(next);
              void engine.change();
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
            disabled={engine.busy || !active}
            open={optionMenu === 'chapters'}
            setOpen={(open) => (optionMenu = open ? 'chapters' : null)}
            select={(value) => void engine.seek(chapters[Number(value)].start)}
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
              engine.info,
              menuQuality,
              deliveredQuality,
            )}
            disabled={engine.busy || !active}
            open={optionMenu === 'quality'}
            setOpen={(open) => (optionMenu = open ? 'quality' : null)}
            select={(quality) => void engine.change({ quality })}
          >
            {#snippet icon()}<Settings2 size={20} />{/snippet}
          </PlayerOption>
          <PlayerOption
            label="Audio"
            value={engine.audio === null ? 'default' : String(engine.audio)}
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
            disabled={engine.busy || !active}
            open={optionMenu === 'audio'}
            setOpen={(open) => (optionMenu = open ? 'audio' : null)}
            select={(value) =>
              void engine.change({
                audio: value === 'default' ? null : Number(value),
              })}
          >
            {#snippet icon()}<AudioLines size={20} />{/snippet}
          </PlayerOption>
        {/if}
        <PlayerOption
          label="Subtitles"
          value={subtitles.selected}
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
          steppers={subtitles.shown?.url
            ? [
                {
                  label: 'Offset',
                  value: `${subtitles.offset > 0 ? '+' : ''}${subtitles.offset.toFixed(1)} s`,
                  less: 'Show subtitles earlier',
                  more: 'Show subtitles later',
                  step: (direction) => engine.shiftSubtitles(direction / 10),
                },
                {
                  label: 'Size',
                  value: `${Math.round(subtitles.size * 100)}%`,
                  less: 'Smaller subtitles',
                  more: 'Larger subtitles',
                  step: (direction) => subtitles.resize(direction / 10),
                },
              ]
            : []}
          disabled={engine.busy || !active}
          open={optionMenu === 'subtitles'}
          setOpen={(open) => (optionMenu = open ? 'subtitles' : null)}
          select={(id) => engine.selectSubtitle(id)}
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
