<script lang="ts">
  import ProgressBar from '../../../ui/ProgressBar.svelte';
  import CardTimes from '../../../ui/CardTimes.svelte';
  import LaunchingOverlay from '../../../ui/LaunchingOverlay.svelte';
  import PlatformIcon from '../../../ui/PlatformIcon.svelte';
  import VideoActionsMenu from './VideoActionsMenu.svelte';
  import type { YoutubeVideoActions } from '../../youtube-video-actions';
  import { linuxDesktop } from '../../../api';
  import { longPress } from '../../../long-press';
  import {
    mediaCardMotionClass,
    mediaCardSignalClass as signalBadgeClass,
    mediaCardThumbnailClass,
  } from '../../../ui/styles';

  import { youtubeVideoPresentation } from '../../youtube-video-presentation';
  import { withNativePosition } from '../../../native-playback';

  import { Download } from '@lucide/svelte';
  import type {
    YoutubeCardShortcut,
    YoutubeDownloadEvent,
    YoutubeWatchlist,
    YoutubeVideo,
  } from '../../types';
  import YoutubeThumbnail from './YoutubeThumbnail.svelte';
  import { relativeTime, youtubeAvatarSet } from '../../utils';

  // WebKitGTK lays out every loaded card again whenever the grid's zoom changes,
  // which delays the animation by the length of the feed.
  const skipOffscreenClass = linuxDesktop
    ? '[contain-intrinsic-size:auto_17rem] [content-visibility:auto]'
    : '';

  let {
    actions,
    video,
    avatarSizes,
    playerReady,
    downloadsEnabled,
    fadeWatchedCards,
    youtubeCardShortcuts,
    isPlaying,
    isLaunching,
    downloadBusy,
    downloadEvent,
    watchlists,
    menuOpen,
    shortcutDeleteConfirming,
    onMenuToggle,
    onShortcutDeleteRequest,
    onShortcutDeleteCancel,
    providerIcon = false,
  }: {
    actions: YoutubeVideoActions;
    video: YoutubeVideo;
    /** The channel avatar's on-screen width, for picking its image size. */
    avatarSizes: string;
    playerReady: boolean;
    downloadsEnabled: boolean;
    fadeWatchedCards: boolean;
    youtubeCardShortcuts: YoutubeCardShortcut[];
    isPlaying: boolean;
    isLaunching: boolean;
    downloadBusy: boolean;
    downloadEvent?: YoutubeDownloadEvent;
    watchlists: YoutubeWatchlist[];
    menuOpen: boolean;
    shortcutDeleteConfirming: boolean;
    onMenuToggle: () => void;
    onShortcutDeleteRequest: () => void;
    onShortcutDeleteCancel: () => void;
    /** Shows the YouTube logo under the avatar, for rows that mix media. */
    providerIcon?: boolean;
  } = $props();

  const current = $derived(withNativePosition(video));
  const presentation = $derived(
    youtubeVideoPresentation(current, {
      playerReady,
      downloadsEnabled,
      isPlaying,
      isLaunching,
      downloadBusy,
      downloadEvent,
    }),
  );
  const activeDownload = $derived(presentation.activeDownload);
  const downloadReady = $derived(presentation.downloadReady);
  const downloadPending = $derived(presentation.downloadPending);
  const canPlay = $derived(presentation.canPlay);

  const isBusy = $derived(presentation.isBusy);
  const tracksVideoProgress = $derived(presentation.tracksVideoProgress);

  const showPosition = $derived(presentation.showPosition);
  const primaryLabel = $derived(presentation.primaryLabel);
  const downloadPercent = $derived(presentation.downloadPercent);
  const downloadLabel = $derived(presentation.downloadLabel);
  const downloadFormatLabel = $derived(presentation.downloadFormatLabel);
  const readyDownloadTitle = $derived(presentation.readyDownloadTitle);
  const signalShown = $derived(
    isLaunching ||
      isPlaying ||
      video.isLive ||
      video.isUpcoming ||
      video.isLiveReplay ||
      presentation.unavailable,
  );

  let thumbnailAspectRatio = $state(16 / 9);

  const downloadBadgeClass =
    'border border-[color-mix(in_srgb,var(--success)_55%,var(--line-strong))] bg-[color-mix(in_srgb,var(--success)_12%,rgba(5,7,10,0.9))] px-[0.45rem] py-[0.28rem] card-text-[0.58rem] font-bold tracking-[0.1em] text-success uppercase shadow-[0_0_14px_color-mix(in_srgb,var(--success)_18%,transparent)] phone-card:card-pixels phone-card:px-1.5 phone-card:py-0.75 phone-card:text-[8.5px]';

  function updateThumbnailRatio(event: Event) {
    const image = event.currentTarget as HTMLImageElement;
    if (image.naturalWidth > 0 && image.naturalHeight > 0) {
      thumbnailAspectRatio = image.naturalWidth / image.naturalHeight;
    }
  }
</script>

<article
  use:longPress={() => {
    if (!menuOpen) onMenuToggle();
  }}
  data-video-id={video.videoId}
  data-playing={isPlaying}
  class={`group group/media-card relative flex h-full flex-col overflow-hidden border bg-surface shadow-card ${skipOffscreenClass} ${mediaCardMotionClass} touch:select-none touch:[-webkit-touch-callout:none] ${fadeWatchedCards && video.isWatched && !isBusy ? 'opacity-55 focus-within:opacity-100 hover:opacity-100' : 'opacity-100'} ${menuOpen || shortcutDeleteConfirming ? 'z-50' : ''} ${isBusy ? 'border-accent' : menuOpen || shortcutDeleteConfirming ? 'border-line-strong' : 'border-line hover:border-line-strong'}`}
>
  {#if isPlaying}
    <span
      aria-hidden="true"
      class="pointer-events-none absolute inset-0 z-20 border-3 border-accent"
    ></span>
  {/if}
  <VideoActionsMenu
    {presentation}
    {watchlists}
    {video}
    {onMenuToggle}
    {youtubeCardShortcuts}
    {actions}
    {onShortcutDeleteRequest}
    {onShortcutDeleteCancel}
    {downloadBusy}
    {isPlaying}
    {menuOpen}
    {shortcutDeleteConfirming}
    {downloadsEnabled}
  />

  <button
    type="button"
    disabled={!canPlay}
    class={`relative w-full shrink-0 overflow-hidden bg-[linear-gradient(130deg,#121923,#080b10_60%)] text-left ${isBusy ? 'disabled:opacity-100' : ''}`}
    style={`aspect-ratio:${thumbnailAspectRatio}`}
    aria-label={`${primaryLabel}: ${video.title}`}
    onclick={() => actions.onPlay(video)}
  >
    <YoutubeThumbnail
      url={presentation.unavailable ? null : video.thumbnailUrl}
      class={`absolute inset-0 size-full object-contain ${mediaCardThumbnailClass}`}
      sizes="auto, 350px"
      onload={updateThumbnailRatio}
    >
      {#snippet fallback()}
        <span
          class="absolute inset-0 bg-[repeating-linear-gradient(135deg,transparent_0_18px,color-mix(in_srgb,var(--accent)_7%,transparent)_18px_19px)]"
        ></span>
        <span class="absolute bottom-4 left-4 font-mono text-4xl text-white/10"
          >{video.videoId.slice(0, 4).toUpperCase()}</span
        >
      {/snippet}
    </YoutubeThumbnail>
    <span
      class="absolute inset-0 bg-linear-to-t from-black/45 via-transparent to-transparent"
    ></span>
    {#if isLaunching}<LaunchingOverlay label={`Starting ${video.title}`} />{/if}
    <CardTimes
      duration={tracksVideoProgress ? video.durationSeconds : null}
      position={current.positionSeconds}
      {showPosition}
      playing={isPlaying}
    />
    {#if isLaunching}<span
        class={`${signalBadgeClass} absolute top-2 left-2 animate-pulse`}
        >Launching</span
      >{:else if isPlaying}<span
        class={`${signalBadgeClass} absolute top-2 left-2`}>Playing</span
      >{:else if presentation.unavailable}<span
        class={`${signalBadgeClass} absolute top-2 left-2`}
        title="No longer available on YouTube">Unavailable</span
      >{:else if video.isLive}<span
        class={`${signalBadgeClass} absolute top-2 left-2`}>Live</span
      >{:else if video.isUpcoming}<span
        class={`${signalBadgeClass} absolute top-2 left-2`}>Upcoming</span
      >{:else if video.isLiveReplay}<span
        class={`${signalBadgeClass} absolute top-2 left-2`}>Live replay</span
      >{/if}
    {#if downloadReady && activeDownload}<span
        class={`${downloadBadgeClass} absolute left-2 flex max-w-[calc(100%-1rem)] items-center whitespace-nowrap gap-1 ${signalShown ? 'top-10' : 'top-2'}`}
        title={readyDownloadTitle ?? undefined}
        ><Download class="size-3" />{downloadFormatLabel ?? 'Downloaded'}</span
      >{:else if downloadLabel}<span
        class={`${downloadBadgeClass} absolute left-2 max-w-[calc(100%-1rem)] truncate ${signalShown ? 'top-10' : 'top-2'}`}
        title={activeDownload?.errorMessage ?? downloadLabel}
        >{downloadLabel}</span
      >{/if}
    {#if downloadPending && downloadPercent !== null}
      <ProgressBar
        value={downloadPercent}
        class="absolute inset-x-0 bottom-1 bg-success/18 text-success"
        barClass="shadow-[0_0_12px_var(--success)]"
      />
    {/if}
    {#if tracksVideoProgress && current.watchedPercentage > 0}
      <ProgressBar
        value={current.watchedPercentage}
        class="absolute inset-x-0 bottom-0 bg-white/12"
        barClass="shadow-accent-glow"
      />
    {/if}
  </button>

  <div class="flex flex-1 items-start gap-3 p-4 pb-5">
    <div class="flex shrink-0 flex-col items-center gap-2">
      {#if video.channelThumbnailUrl}
        <img
          class="size-9 rounded-full border border-line object-cover"
          src={video.channelThumbnailUrl}
          srcset={youtubeAvatarSet(video.channelThumbnailUrl)}
          sizes={avatarSizes}
          alt=""
          loading="lazy"
        />
      {:else}
        <span
          class="grid size-9 place-items-center rounded-full border border-line bg-surface-soft card-text-[12px] text-accent"
        >
          {video.channelName.slice(0, 1).toUpperCase()}
        </span>
      {/if}
      {#if providerIcon}<PlatformIcon
          provider="youtube"
          class="size-4.5 text-accent"
        />{/if}
    </div>
    <div class="min-w-0 flex-1 phone-card:card-pixels">
      <div
        class="mb-2 flex items-center justify-between gap-3 card-text-[0.62rem] tracking-[0.08em] text-muted uppercase phone-card:mb-1 phone-card:text-[9px]"
      >
        <span class="min-w-0 flex-1 truncate">{video.channelName}</span><time
          class="shrink-0 whitespace-nowrap"
          datetime={video.actualStartAt ??
            video.scheduledStartAt ??
            video.publishedAt}
          >{video.isLive
            ? 'Live now'
            : video.isUpcoming && video.scheduledStartAt
              ? relativeTime(video.scheduledStartAt)
              : relativeTime(video.publishedAt)}</time
        >
      </div>
      <h3
        class="card-text-[0.94rem] leading-[1.33] font-medium tracking-[-0.02em] phone-card:text-xs phone-card:leading-tight"
      >
        {video.title}
      </h3>
    </div>
  </div>
</article>
