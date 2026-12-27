<script lang="ts">
  import ProgressBar from '../../../ui/ProgressBar.svelte';
  import LaunchingOverlay from '../../../ui/LaunchingOverlay.svelte';
  import ListSidebarCard from '../../../ui/ListSidebarCard.svelte';
  import { touchDevice } from '../../../responsive';
  import type { YoutubeVideoActions } from '../../youtube-video-actions';

  import { youtubeVideoPresentation } from '../../youtube-video-presentation';
  import { withNativePosition } from '../../../native-playback';
  import { DropdownMenu } from 'bits-ui';
  import MenuBackdrop, {
    ignoreBackdrop,
  } from '../../../ui/MenuBackdrop.svelte';
  import {
    ArrowRightLeft,
    Download,
    Eye,
    EyeOff,
    HardDriveDownload,
    Trash2,
    X,
  } from '@lucide/svelte';
  import { deviceCopies } from '../../../device-copies/copies.svelte';
  import {
    youtubeCopyAvailable,
    youtubeCopyId,
    youtubeCopySource,
  } from '../../youtube-device-copies';
  import type { YoutubeDownloadEvent, YoutubeVideo } from '../../types';
  import YoutubeThumbnail from './YoutubeThumbnail.svelte';
  import { formatClock } from '../../utils';

  let {
    actions: videoActions,
    video,
    downloadEvent,
    downloadBusy,
    isPlaying = false,
    isLaunching = false,
    playerReady,
    downloadsEnabled,
    sortable = false,
    dragging = false,
    suppressClick = false,
    onRemove,
    destinations,
    onMove,
    onReorderStart,
  }: {
    actions: YoutubeVideoActions;
    video: YoutubeVideo;
    downloadEvent?: YoutubeDownloadEvent;
    downloadBusy: boolean;
    isPlaying?: boolean;
    isLaunching?: boolean;
    playerReady: boolean;
    downloadsEnabled: boolean;
    sortable?: boolean;
    dragging?: boolean;
    suppressClick?: boolean;
    onRemove: (video: YoutubeVideo) => void;
    /** The other watchlists the video can move to. */
    destinations: { id: number; name: string }[];
    onMove: (watchlistId: number, video: YoutubeVideo) => void;
    onReorderStart?: (event: PointerEvent) => void;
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
  const canDownload = $derived(presentation.canDownload);
  const isBusy = $derived(presentation.isBusy);
  const tracksVideoProgress = $derived(presentation.tracksVideoProgress);
  const deviceCopy = $derived(deviceCopies.get(youtubeCopyId(video)));
  const canSaveCopy = $derived(
    youtubeCopyAvailable(video, downloadsEnabled, downloadReady),
  );
  const deviceCopyLabel = $derived(
    !deviceCopy
      ? 'Save to device'
      : deviceCopy.state === 'complete'
        ? 'Delete from device'
        : 'Stop saving to device',
  );

  const showPosition = $derived(presentation.showPosition);
  const remainingSeconds = $derived(presentation.remainingSeconds);
  const downloadPercent = $derived(presentation.downloadPercent);
  const progressPercent = $derived(presentation.progressPercent);
  const downloadLabel = $derived(
    presentation.downloadLabel ??
      (downloadReady
        ? (presentation.downloadFormatLabel ?? 'Downloaded')
        : null),
  );
  let thumbnailAspectRatio = $state(16 / 9);
  let moveOpen = $state(false);
  // The status line stops before the hover buttons while they show.
  const actionRoom = $derived(
    touchDevice.current
      ? undefined
      : ['6rem', '8rem', '10rem'][
          Number((tracksVideoProgress || !!deviceCopy) && deviceCopies.active) +
            Number(destinations.length > 0)
        ],
  );

  function updateThumbnailRatio(event: Event) {
    const image = event.currentTarget as HTMLImageElement;
    if (image.naturalWidth > 0 && image.naturalHeight > 0) {
      thumbnailAspectRatio = image.naturalWidth / image.naturalHeight;
    }
  }
</script>

<ListSidebarCard
  title={video.title}
  canPlay={presentation.canPlay}
  {isPlaying}
  {sortable}
  {dragging}
  {suppressClick}
  closeActionsLabel="Close watchlist video actions"
  onPlay={() => videoActions.onPlay(video)}
  {onReorderStart}
>
  {#snippet thumbnail()}
    <div
      class="relative w-[min(10rem,42%)] shrink-0 overflow-hidden bg-[linear-gradient(130deg,#121923,#080b10_60%)]"
      style={`aspect-ratio:${thumbnailAspectRatio}`}
    >
      <YoutubeThumbnail
        url={presentation.unavailable ? null : video.thumbnailUrl}
        class="absolute inset-0 size-full object-contain"
        sizes="auto, 160px"
        draggable="false"
        onload={updateThumbnailRatio}
      />
      {#if isLaunching}<LaunchingOverlay
          label={`Starting ${video.title}`}
        />{/if}
      {#if showPosition}
        <span
          class="absolute bottom-2 left-1 border border-accent/45 bg-black/75 px-1.5 py-0.5 font-mono card-text-[0.6rem] text-accent"
        >
          {formatClock(current.positionSeconds)}
        </span>
      {/if}
      {#if tracksVideoProgress && video.durationSeconds}
        <span
          class="absolute right-1 bottom-2 border border-white/20 bg-black/75 px-1.5 py-0.5 font-mono card-text-[0.6rem] text-white"
        >
          {isPlaying && remainingSeconds !== null
            ? `-${formatClock(remainingSeconds)}`
            : formatClock(video.durationSeconds)}
        </span>
      {/if}
      {#if downloadPending && downloadPercent !== null}
        <ProgressBar
          value={downloadPercent}
          class="absolute inset-x-0 bottom-1 bg-success/18 text-success"
          barClass="shadow-[0_0_12px_var(--success)] transition-[width] duration-150 motion-reduce:transition-none"
        />
      {/if}
      {#if tracksVideoProgress && progressPercent > 0}
        <ProgressBar
          value={progressPercent}
          class="absolute inset-x-0 bottom-0 bg-white/12"
          barClass="shadow-accent-glow"
        />
      {/if}
    </div>
  {/snippet}
  {#snippet details()}
    <p
      class="mt-0.5 truncate card-text-[0.62rem] tracking-[0.08em] text-muted uppercase"
    >
      {video.channelName}
    </p>
    <span
      style:--action-room={actionRoom}
      class={`mt-auto min-w-0 truncate group-hover/list-item:pr-(--action-room) group-has-focus-visible/list-item:pr-(--action-room) group-has-data-[state=open]/list-item:pr-(--action-room) card-text-[0.58rem] font-bold tracking-[0.1em] uppercase ${downloadLabel && !['failed', 'interrupted'].includes(activeDownload?.status ?? '') ? 'text-success' : activeDownload?.status === 'failed' ? 'text-danger' : 'text-muted'}`}
    >
      {#if downloadReady && downloadLabel}
        <span class="inline-flex items-center gap-1">
          <Download class="size-3 shrink-0" />
          {downloadLabel}
        </span>
      {:else if activeDownload?.status === 'downloading'}
        <span class="inline-flex items-center gap-1">
          <Download class="size-3 shrink-0" />
          {downloadPercent === null ? '…' : `${Math.round(downloadPercent)}%`}
        </span>
      {:else}
        {downloadLabel ?? 'Remote'}
      {/if}
    </span>
  {/snippet}
  {#snippet actions({
    actionClass,
    close,
  }: {
    actionClass: string;
    close: () => void;
  })}
    {@const run = (action: (video: YoutubeVideo) => void) => {
      close();
      action(video);
    }}
    <button
      type="button"
      class={actionClass}
      title={video.isWatched ? 'Mark unwatched' : 'Mark watched'}
      disabled={!tracksVideoProgress || isBusy}
      onclick={() =>
        run(
          video.isWatched
            ? videoActions.onMarkUnwatched
            : videoActions.onMarkWatched,
        )}
      >{#if video.isWatched}<EyeOff class="size-3.5" />{:else}<Eye
          class="size-3.5"
        />{/if}{#if touchDevice.current}<span
          >{video.isWatched ? 'Mark unwatched' : 'Mark watched'}</span
        >{/if}</button
    >
    {#if downloadPending}
      <button
        type="button"
        class={actionClass}
        title="Cancel download"
        disabled={downloadBusy}
        onclick={() => run(videoActions.onCancelDownload)}
        ><X class="size-3.5" />{#if touchDevice.current}<span
            >Cancel download</span
          >{/if}</button
      >
    {:else if downloadReady}
      <button
        type="button"
        class={`${actionClass} hover:text-danger`}
        title="Delete download"
        disabled={downloadBusy || isPlaying}
        onclick={() => run(videoActions.onDeleteDownload)}
        ><Trash2 class="size-3.5" />{#if touchDevice.current}<span
            >Delete download</span
          >{/if}</button
      >
    {:else}
      <button
        type="button"
        class={actionClass}
        title="Download"
        disabled={!canDownload}
        onclick={() => run(videoActions.onDownload)}
        ><Download class="size-3.5" />{#if touchDevice.current}<span
            >Download</span
          >{/if}</button
      >
    {/if}
    {#if (deviceCopy || tracksVideoProgress) && deviceCopies.active}
      <button
        type="button"
        class={actionClass}
        title={deviceCopyLabel}
        disabled={!deviceCopy && !canSaveCopy}
        onclick={() =>
          run((item) =>
            deviceCopy
              ? void deviceCopies.remove(deviceCopy.media_id)
              : void deviceCopies.save(youtubeCopySource(item)),
          )}
        >{#if !deviceCopy}<HardDriveDownload
            class="size-3.5"
          />{:else if deviceCopy.state === 'complete'}<Trash2
            class="size-3.5"
          />{:else}<X class="size-3.5" />{/if}{#if touchDevice.current}<span
            >{deviceCopyLabel}</span
          >{/if}</button
      >
    {/if}
    {#if destinations.length && touchDevice.current}
      {#each destinations as destination (destination.id)}
        <button
          type="button"
          class={actionClass}
          onclick={() => run((item) => onMove(destination.id, item))}
          ><ArrowRightLeft class="size-3.5" /><span class="truncate"
            >Move to {destination.name}</span
          ></button
        >
      {/each}
    {:else if destinations.length}
      <DropdownMenu.Root bind:open={moveOpen}>
        <DropdownMenu.Trigger>
          {#snippet child({ props })}<button
              {...props}
              type="button"
              class={actionClass}
              title="Move to…"
              aria-label="Move to…"><ArrowRightLeft class="size-3.5" /></button
            >{/snippet}
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          {#if moveOpen}<MenuBackdrop close={() => (moveOpen = false)} />{/if}
          <DropdownMenu.Content
            align="end"
            sideOffset={4}
            collisionPadding={8}
            preventScroll={false}
            onInteractOutside={ignoreBackdrop}
            aria-label={`Move ${video.title} to`}
            class="z-50 grid max-h-[min(24rem,var(--bits-floating-available-height))] max-w-72 min-w-44 overflow-y-auto border border-line-strong bg-surface-strong p-1.5 shadow-2xl"
          >
            <p
              class="mb-0 px-[0.55rem] pt-1 pb-1.5 text-[9px] font-semibold tracking-[0.12em] text-muted uppercase"
            >
              Move to
            </p>
            {#each destinations as destination (destination.id)}
              <DropdownMenu.Item
                class="flex h-8 w-full cursor-default items-center px-[0.55rem] text-left text-[0.7rem] whitespace-nowrap text-muted outline-none data-[highlighted]:bg-accent-soft data-[highlighted]:text-foreground"
                onSelect={() => run((item) => onMove(destination.id, item))}
                ><span class="truncate">{destination.name}</span
                ></DropdownMenu.Item
              >
            {/each}
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    {/if}
    <button
      type="button"
      class={`${actionClass} hover:text-danger`}
      title="Remove from watchlist"
      onclick={() => run(onRemove)}
      ><X class="size-3.5" />{#if touchDevice.current}<span
          >Remove from watchlist</span
        >{/if}</button
    >
  {/snippet}
</ListSidebarCard>
