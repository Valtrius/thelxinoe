<script lang="ts">
  import { untrack } from 'svelte';
  import type { YoutubeVideoActions } from '../../youtube-video-actions';
  import { createStickyGroupHeaders } from '../../youtube-sticky-headers';

  import type {
    YoutubeCardShortcut,
    YoutubeDownloadEvent,
    YoutubeWatchlist,
  } from '../../types';
  import type { YoutubeVideoGroup } from '../../youtube-feed';
  import { eyebrowTextClass as eyebrowClass } from '../../../ui/styles';
  import VideoCard from './VideoCard.svelte';
  import CardPlaceholder from '../../../ui/CardPlaceholder.svelte';
  import { CardMounting } from '../../../card-mounting.svelte';
  import { cardAvatarSizes } from '../../../card-grid-zoom';
  import { skipOffscreenCards } from '../../../offscreen-cards';

  let {
    actions,
    groups,
    showGroupHeaders,
    cardColumns,
    fadeWatchedCards,
    youtubeCardShortcuts,
    playerReady,
    downloadsEnabled,
    activeVideoIds,
    launchingVideoIds,
    downloadBusyIds,
    downloadProgress,
    watchlists,
    hasMore,
    loadingMore,
    onLoadMore,
  }: {
    actions: YoutubeVideoActions;
    groups: YoutubeVideoGroup[];
    showGroupHeaders: boolean;
    cardColumns: number;
    fadeWatchedCards: boolean;
    youtubeCardShortcuts: YoutubeCardShortcut[];
    playerReady: boolean;
    downloadsEnabled: boolean;
    activeVideoIds: Set<string>;
    launchingVideoIds: Set<string>;
    downloadBusyIds: Set<string>;
    downloadProgress: Map<string, YoutubeDownloadEvent>;
    watchlists: YoutubeWatchlist[];
    hasMore: boolean;
    loadingMore: boolean;
    onLoadMore: () => void;
  } = $props();

  let loadMoreTarget = $state<HTMLDivElement | null>(null);
  let openMenuVideoId = $state<string | null>(null);
  let confirmingShortcutDeleteVideoId = $state<string | null>(null);
  let observedCardColumns = $state(untrack(() => cardColumns));

  function closeCardActions() {
    openMenuVideoId = null;
    confirmingShortcutDeleteVideoId = null;
  }

  function toggleMenu(videoId: string) {
    confirmingShortcutDeleteVideoId = null;
    openMenuVideoId = openMenuVideoId === videoId ? null : videoId;
  }

  $effect(() => {
    const next = cardColumns;
    if (next === observedCardColumns) return;
    observedCardColumns = next;
    closeCardActions();
  });

  // Where each group's videos start in the whole feed.
  const starts = $derived.by(() => {
    let start = 0;
    return groups.map((group) => {
      const first = start;
      start += group.videos.length;
      return first;
    });
  });
  const mounting = new CardMounting(() =>
    groups.reduce((total, group) => total + group.videos.length, 0),
  );

  const trackStickyGroupHeader = createStickyGroupHeaders();
  const avatarSizes = $derived(cardAvatarSizes(cardColumns));

  $effect(() => {
    const target = loadMoreTarget;
    if (!target || !hasMore || loadingMore) return;
    const root = target.closest<HTMLElement>('[data-feed-scroll]');
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) onLoadMore();
      },
      { root, rootMargin: '400px 0px' },
    );
    observer.observe(target);
    return () => observer.disconnect();
  });
</script>

{#if openMenuVideoId || confirmingShortcutDeleteVideoId}
  <button
    type="button"
    class="fixed inset-0 z-40 cursor-default bg-transparent"
    aria-label={confirmingShortcutDeleteVideoId
      ? 'Cancel deleting download'
      : 'Close video actions'}
    onclick={closeCardActions}
  ></button>
{/if}

{#each groups as group, position (group.key)}
  <section class="pb-2">
    {#if showGroupHeaders}
      <h2
        use:trackStickyGroupHeader
        data-card-group-header
        data-sidebar-resize="xy"
        data-layout-key={`youtube-group:${group.key}`}
        class="sticky top-0 z-10 border-b border-line bg-transparent py-2 text-xs font-semibold tracking-[0.08em] text-foreground uppercase data-stuck:bg-background/95 data-stuck:backdrop-blur"
      >
        <span data-sidebar-resize="xy-pos" class="feed-group-label"
          >{group.label}</span
        >
      </h2>
    {/if}
    <div class="flow-root pt-3" data-sidebar-resize="y-pos">
      <div
        use:skipOffscreenCards={{ kind: 'video', reach: mounting.reach }}
        data-card-grid
        data-sidebar-resize="media"
        data-sidebar-group
        class="grid items-stretch [contain:layout_style]"
      >
        {#each group.videos as video, offset (video.videoId)}
          {@const index = starts[position] + offset}
          {#if index < mounting.count}<div
              data-layout-key={`youtube-video:${video.videoId}`}
              class="h-full min-w-0"
            >
              <VideoCard
                {actions}
                {video}
                {avatarSizes}
                {playerReady}
                {downloadsEnabled}
                {fadeWatchedCards}
                {youtubeCardShortcuts}
                isPlaying={activeVideoIds.has(video.videoId)}
                isLaunching={launchingVideoIds.has(video.videoId)}
                downloadBusy={downloadBusyIds.has(video.videoId)}
                downloadEvent={downloadProgress.get(video.videoId)}
                {watchlists}
                menuOpen={openMenuVideoId === video.videoId}
                shortcutDeleteConfirming={confirmingShortcutDeleteVideoId ===
                  video.videoId}
                onMenuToggle={() => toggleMenu(video.videoId)}
                onShortcutDeleteRequest={() => {
                  openMenuVideoId = null;
                  confirmingShortcutDeleteVideoId = video.videoId;
                }}
                onShortcutDeleteCancel={() =>
                  (confirmingShortcutDeleteVideoId = null)}
              />
            </div>{:else}<CardPlaceholder
              key={`youtube-video:${video.videoId}`}
              {index}
            />{/if}
        {/each}
      </div>
    </div>
  </section>
{/each}

<div bind:this={loadMoreTarget} class="h-px" aria-hidden="true"></div>
{#if loadingMore}
  <p
    class={`${eyebrowClass} sticky bottom-2 mx-auto w-fit bg-surface px-3 py-2`}
  >
    Loading cached feed…
  </p>
{/if}
