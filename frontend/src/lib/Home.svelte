<script module lang="ts">
  import { SvelteSet } from 'svelte/reactivity';
  // Accounts a load found disconnected this session. Their feeds are no
  // longer read beside the account until it connects.
  const disconnected = new SvelteSet<string>();
</script>

<script lang="ts">
  import { onServerEvent, revisions } from './server-events.svelte';
  import { onMount, untrack } from 'svelte';
  import { Radio } from '@lucide/svelte';
  import { api, type User } from './api';
  import { inBackground } from './page-readiness';
  import type { MediaChoice, PlayingMedia } from './playback';
  import { providers } from './providers/availability';
  import {
    api as providerApi,
    downloadEvent,
    rememberVideos,
    type OnlineAccount,
    type KickFeed,
  } from './providers/api';
  import { createHomeVideoCards } from './providers/home-video-cards.svelte';
  import type {
    YoutubeProgressEvent,
    YoutubeVideo,
    TwitchLiveStream,
  } from './providers/types';
  import { twitchPreview, twitchPreviewSet } from './providers/utils';
  import { LatestRequest } from './latest-request';
  import { RefreshTask } from './refresh-task';
  import { navigationCache } from './navigation-cache';
  import { appearance } from './appearance';
  import { cardAvatarSizes } from './card-grid-zoom';
  import { compactViewport } from './responsive';
  import Button from './ui/Button.svelte';
  import Notice from './ui/Notice.svelte';
  import LibraryCard from './ui/LibraryCard.svelte';
  import { activity, byMedia } from './activity';
  import MediaRow from './ui/MediaRow.svelte';
  import MediaSkeleton from './ui/MediaSkeleton.svelte';
  import LiveCard from './providers/components/ui/LiveCard.svelte';
  import LiveCardBadge from './providers/components/ui/LiveCardBadge.svelte';
  import VideoCard from './providers/components/youtube/VideoCard.svelte';
  import PlatformIcon from './ui/PlatformIcon.svelte';

  let {
    user,
    playing,
    play,
    navigate,
    details,
  }: {
    user: User;
    playing: PlayingMedia[];
    play: (choice: MediaChoice) => Promise<void>;
    navigate: (section: string) => void;
    details: (id: string, kind: string) => void;
  } = $props();

  type Item = {
    id: string;
    kind: string;
    title: string;
    available: boolean;
    watched?: boolean;
    artwork_url?: string;
    year?: number | null;
    show_title?: string;
    position?: number;
    duration?: number;
    fileId?: string;
    last_played?: number;
    video?: YoutubeVideo;
  };
  type Library = {
    continue_watching: Item[];
    next_up: Item[];
    watch_later: Item[];
    favorites: Item[];
  };
  type YoutubeHome = {
    continue_watching: (YoutubeVideo & { last_played: number })[];
    next_up: YoutubeVideo[];
  };
  type Stream = {
    provider: 'twitch' | 'kick';
    id: string;
    name: string;
    title: string;
    thumbnail?: string | null;
    thumbnailSet?: string;
    avatar?: string | null;
    category?: string | null;
    viewerCount: number;
    startedAt: string;
  };
  const emptyLibrary = (): Library => ({
    continue_watching: [],
    next_up: [],
    watch_later: [],
    favorites: [],
  });
  let library = $state<Library>(emptyLibrary());
  let youtube = $state<YoutubeHome>({ continue_watching: [], next_up: [] });
  let twitch = $state<TwitchLiveStream[]>([]);
  // How many cards each source's rows ask for. It doubles as the reader nears
  // the end of one, until the server has no more than that.
  const firstCards = 20;
  const mostCards = 1000;
  const wanted = $state({
    library: firstCards,
    youtube: firstCards,
    twitch: firstCards,
  });
  type Rows = keyof typeof wanted;
  // The size the rows on screen were read with.
  let held = $state({ library: 0, youtube: 0, twitch: 0 });
  const full = (source: Rows, cards: unknown[]) =>
    held[source] > 0 && cards.length >= held[source];
  function more(...sources: Rows[]) {
    for (const source of sources) {
      if (held[source] < wanted[source] || wanted[source] >= mostCards)
        continue;
      wanted[source] *= 2;
      void reads[source].refresh();
    }
  }
  let kick = $state<KickFeed['items']>([]);
  let errors = $state({ library: '', youtube: '', twitch: '', kick: '' });
  let loading = $state({
    library: true,
    youtube: true,
    twitch: true,
    kick: true,
  });
  let loaded = $state({
    library: false,
    youtube: false,
    twitch: false,
    kick: false,
  });
  const initialLoading = $derived({
    library: loading.library && !loaded.library,
    youtube: loading.youtube && !loaded.youtube,
    twitch: loading.twitch && !loaded.twitch,
    kick: loading.kick && !loaded.kick,
  });
  let progressReady = false;
  let owner = '';
  const requests = {
    library: new LatestRequest(),
    youtube: new LatestRequest(),
    twitch: new LatestRequest(),
    kick: new LatestRequest(),
  };
  const reads = {
    library: new RefreshTask(loadLibrary, 60_000),
    youtube: new RefreshTask(() => loadYoutube($providers.youtube), 60_000),
    twitch: new RefreshTask(() => loadTwitch($providers.twitch), 60_000),
    kick: new RefreshTask(() => loadKick($providers.kick), 60_000),
  };
  const pending = new SvelteSet<string>();
  const videoCards = createHomeVideoCards({
    play: playVideo,
    downloadChanged: (videoId, download) => updateVideo(videoId, { download }),
  });
  let downloadsEnabled = $state(false);
  const avatarSizes = $derived(
    cardAvatarSizes(compactViewport.current ? 2 : $appearance.video_columns),
  );
  const activityOf = $derived(byMedia($activity));
  const busy = $derived(Object.values(loading).some(Boolean));
  function youtubeItem(video: YoutubeVideo & { last_played?: number }): Item {
    return {
      id: `youtube:${video.videoId}`,
      kind: 'youtube',
      title: video.title,
      available: true,
      last_played: video.last_played,
      video,
    };
  }
  const libraryContinues = $derived(full('library', library.continue_watching));
  const youtubeContinues = $derived(full('youtube', youtube.continue_watching));
  // A source with more cards may still have some to place after its last one.
  const continuing = $derived.by(() => {
    const known = Math.max(
      libraryContinues
        ? (library.continue_watching.at(-1)?.last_played ?? 0)
        : 0,
      youtubeContinues
        ? (youtube.continue_watching.at(-1)?.last_played ?? 0)
        : 0,
    );
    return [
      ...library.continue_watching,
      ...youtube.continue_watching.map(youtubeItem),
    ]
      .filter((item) => (item.last_played ?? 0) >= known)
      .sort(
        (a, b) =>
          (b.last_played ?? 0) - (a.last_played ?? 0) ||
          a.id.localeCompare(b.id),
      );
  });
  const twitchContinues = $derived(full('twitch', twitch));
  const streams = $derived<Stream[]>(
    [
      ...twitch.map((stream) => ({
        provider: 'twitch' as const,
        id: `twitch:${stream.broadcasterId}`,
        name: stream.displayName,
        title: stream.title,
        thumbnail: stream.thumbnailUrl
          ? twitchPreview(stream.thumbnailUrl, 640)
          : undefined,
        thumbnailSet: stream.thumbnailUrl
          ? twitchPreviewSet(stream.thumbnailUrl)
          : undefined,
        avatar: stream.profileImageUrl,
        category: stream.gameName,
        viewerCount: stream.viewerCount,
        startedAt: stream.startedAt,
      })),
      ...kick.map((stream) => ({
        provider: 'kick' as const,
        id: `kick:${stream.slug}`,
        name: stream.display_name || stream.slug,
        title: stream.title,
        thumbnail: stream.thumbnail_url,
        avatar: stream.profile_image_url,
        category: stream.category,
        viewerCount: stream.viewers,
        startedAt: stream.started_at ?? '',
      })),
    ]
      .filter(
        (stream) =>
          !twitchContinues ||
          stream.viewerCount >= (twitch.at(-1)?.viewerCount ?? 0),
      )
      .sort(
        (a, b) => b.viewerCount - a.viewerCount || a.id.localeCompare(b.id),
      ),
  );
  const hasContent = $derived(
    continuing.length ||
      library.next_up.length ||
      youtube.next_up.length ||
      streams.length ||
      library.watch_later.length ||
      library.favorites.length,
  );

  async function loadLibrary() {
    const current = requests.library.begin();
    const limit = wanted.library;
    const path = `/me/home?limit=${limit}`;
    loading.library = true;
    errors.library = '';
    try {
      await navigationCache.read(
        'catalog',
        path,
        () => api<Library>(path),
        (result) => {
          if (current()) {
            library = result;
            held.library = limit;
            loaded.library = true;
          }
        },
      );
    } catch (error) {
      if (current()) errors.library = String(error);
    } finally {
      if (current()) {
        loading.library = false;
        loaded.library = true;
      }
    }
  }
  async function loadYoutube(enabled: boolean) {
    const current = requests.youtube.begin();
    errors.youtube = '';
    loading.youtube = enabled;
    if (!enabled) {
      youtube = { continue_watching: [], next_up: [] };
      loaded.youtube = true;
      return;
    }
    const key = `${user.id}:youtube`;
    const limit = wanted.youtube;
    const readHome = () =>
      api<YoutubeHome>(`/online/youtube/home?limit=${limit}`);
    const home = disconnected.has(key) ? undefined : readHome();
    home?.catch(() => {});
    try {
      const account = await api<OnlineAccount>('/online/youtube');
      if (!current()) return;
      if (account.account.status !== 'connected') {
        disconnected.add(key);
        youtube = { continue_watching: [], next_up: [] };
        if (account.account.status === 'reconnect_required')
          errors.youtube = 'Reconnect YouTube';
        return;
      }
      disconnected.delete(key);
      downloadsEnabled = account.downloads_enabled ?? false;
      videoCards.loadWatchlists();
      const result = await (home ?? readHome());
      if (current()) {
        rememberVideos([...result.continue_watching, ...result.next_up]);
        youtube = result;
        held.youtube = limit;
        errors.youtube = account.sync?.error ?? '';
      }
    } catch (error) {
      if (current()) {
        youtube = { continue_watching: [], next_up: [] };
        errors.youtube = String(error);
      }
    } finally {
      if (current()) {
        loading.youtube = false;
        loaded.youtube = true;
      }
    }
  }
  async function loadTwitch(enabled: boolean) {
    const current = requests.twitch.begin();
    errors.twitch = '';
    loading.twitch = enabled;
    if (!enabled) {
      twitch = [];
      loaded.twitch = true;
      return;
    }
    const key = `${user.id}:twitch`;
    const limit = wanted.twitch;
    const readFeed = () => providerApi.twitchStreams(limit);
    const feed = disconnected.has(key) ? undefined : readFeed();
    feed?.catch(() => {});
    try {
      const account = await api<OnlineAccount>('/online/twitch');
      if (!current()) return;
      if (account.account.status !== 'connected') {
        disconnected.add(key);
        twitch = [];
        if (account.account.status === 'reconnect_required')
          errors.twitch = 'Reconnect Twitch';
        return;
      }
      disconnected.delete(key);
      if (
        account.sync?.error ||
        !account.sync?.last_complete ||
        account.sync.last_complete < Date.now() / 1000 - 300
      ) {
        twitch = [];
        errors.twitch =
          account.sync?.error || 'Twitch live status is out of date';
        return;
      }
      const result = await (feed ?? readFeed());
      if (current()) {
        twitch = result.streams;
        held.twitch = limit;
      }
    } catch (error) {
      if (current()) {
        twitch = [];
        errors.twitch = String(error);
      }
    } finally {
      if (current()) {
        loading.twitch = false;
        loaded.twitch = true;
      }
    }
  }
  async function loadKick(enabled: boolean) {
    const current = requests.kick.begin();
    errors.kick = '';
    loading.kick = enabled;
    if (!enabled) {
      kick = [];
      loaded.kick = true;
      return;
    }
    try {
      const result = await api<KickFeed>('/online/kick?live=true');
      if (!current()) return;
      if (!result.connected || !result.configured) {
        kick = [];
        return;
      }
      const stale = result.items.filter(
        (item) =>
          item.error ||
          (item.live === true && item.updated_at < Date.now() / 1000 - 300),
      );
      kick = result.items.filter(
        (item) =>
          item.live === true &&
          !item.error &&
          item.updated_at >= Date.now() / 1000 - 300,
      );
      errors.kick =
        stale[0]?.error ||
        (stale.length ? 'Kick live status is out of date' : '');
    } catch (error) {
      if (current()) {
        kick = [];
        errors.kick = String(error);
      }
    } finally {
      if (current()) {
        loading.kick = false;
        loaded.kick = true;
      }
    }
  }
  $effect(() => {
    const id = user.id;
    void $providers;
    void revisions.account;
    untrack(() => {
      if (id !== owner) {
        owner = id;
        loaded = { library: false, youtube: false, twitch: false, kick: false };
        library = emptyLibrary();
        youtube = { continue_watching: [], next_up: [] };
        twitch = [];
        kick = [];
      }
      void reads.library.refresh();
      // The page appears with the library; online sources show their
      // skeletons until they arrive.
      inBackground(() => {
        void reads.youtube.refresh();
        void reads.twitch.refresh();
        void reads.kick.refresh();
      });
    });
  });
  $effect(() => {
    void revisions.media;
    untrack(() => {
      if (!progressReady) {
        progressReady = true;
        return;
      }
      void reads.library.refresh();
      void reads.youtube.refresh();
    });
  });
  function updateVideo(videoId: string, change: Partial<YoutubeVideo>) {
    for (const videos of [youtube.continue_watching, youtube.next_up]) {
      const index = videos.findIndex((video) => video.videoId === videoId);
      if (index >= 0) videos[index] = { ...videos[index], ...change };
    }
  }
  onMount(() => {
    // A report moves the card of a video already in progress. A video that
    // starts or changes watched state changes the rows instead.
    const changed = (event: Event) => {
      const progress = (event as CustomEvent<YoutubeProgressEvent>).detail;
      const index = youtube.continue_watching.findIndex(
        (video) => video.videoId === progress.videoId,
      );
      const video = youtube.continue_watching[index];
      if (!video || video.isWatched !== progress.isWatched) {
        void reads.youtube.refresh();
        return;
      }
      youtube.continue_watching[index] = {
        ...video,
        positionSeconds: progress.positionSeconds,
        watchedPercentage: progress.watchedPercentage,
      };
    };
    const removed = (event: Event) =>
      updateVideo((event as CustomEvent<string>).detail, { download: null });
    const stopEvents = onServerEvent(({ kind, payload }) => {
      if (kind === 'online.download.progress') {
        const { download, downloadedBytes, totalBytes, etaSeconds, mediaKind } =
          downloadEvent(payload as Parameters<typeof downloadEvent>[0]);
        updateVideo(download.videoId, {
          download: {
            ...download,
            downloadedBytes,
            totalBytes,
            etaSeconds,
            mediaKind,
          },
        });
      } else if (kind === 'playback.changed') {
        const report = payload as {
          media_id?: string;
          position?: number;
          duration?: number;
        };
        if (report.position === undefined) return;
        for (const item of [...library.continue_watching, ...library.next_up])
          if (item.id === report.media_id) {
            item.position = report.position;
            item.duration = report.duration || item.duration;
          }
      }
    });
    const stops = Object.values(reads).map((read) => read.start(false));
    window.addEventListener('thelxinoe-youtube-progress', changed);
    window.addEventListener('thelxinoe-youtube-download-removed', removed);
    return () => {
      stops.forEach((stop) => stop());
      stopEvents();
      window.removeEventListener('thelxinoe-youtube-progress', changed);
      window.removeEventListener('thelxinoe-youtube-download-removed', removed);
      Object.values(requests).forEach((request) => request.invalidate());
    };
  });
  async function launch(choice: MediaChoice) {
    if (
      pending.has(choice.id) ||
      playing.some((media: PlayingMedia) => media.id === choice.id)
    )
      return;
    pending.add(choice.id);
    try {
      await play(choice);
    } finally {
      pending.delete(choice.id);
    }
  }
  function playItem(item: Item, resume = false) {
    if (['show', 'season', 'artist', 'album'].includes(item.kind)) {
      details(item.id, item.kind);
      return;
    }
    void launch({
      id: item.id,
      kind: item.kind,
      title: item.title,
      fileId: item.fileId,
      position: resume ? item.position : undefined,
    });
  }
  function playVideo(video: YoutubeVideo, beginning = false) {
    void launch({
      id: `youtube:${video.videoId}`,
      kind: 'youtube',
      title: video.title,
      position:
        !beginning && video.positionSeconds > 1 ? video.positionSeconds : 0,
    });
  }
  const isPlaying = (id: string) =>
    playing.some((media: PlayingMedia) => media.id === id);
</script>

{#snippet videoCard(video: YoutubeVideo, row: string, providerIcon: boolean)}
  {@const id = `youtube:${video.videoId}`}
  <div data-layout-key={`${row}:${id}`} class="h-full min-w-0">
    <VideoCard
      actions={videoCards.actions}
      {video}
      {avatarSizes}
      playerReady
      {downloadsEnabled}
      fadeWatchedCards={$appearance.fade_watched}
      youtubeCardShortcuts={$appearance.youtube_card_shortcuts}
      isPlaying={isPlaying(id)}
      isLaunching={pending.has(id) ||
        playing.some(
          (media: PlayingMedia) => media.id === id && media.launching,
        )}
      downloadBusy={videoCards.downloadBusy(video.videoId)}
      watchlists={videoCards.watchlists}
      menuOpen={videoCards.menu === video.videoId}
      shortcutDeleteConfirming={videoCards.confirmingDelete === video.videoId}
      onMenuToggle={() => videoCards.toggleMenu(video.videoId)}
      onShortcutDeleteRequest={() => videoCards.confirmDelete(video.videoId)}
      onShortcutDeleteCancel={() => videoCards.confirmDelete(null)}
      {providerIcon}
    />
  </div>
{/snippet}

<div class="grid min-w-0 gap-7" aria-busy={busy}>
  {#if videoCards.menu || videoCards.confirmingDelete}
    <button
      type="button"
      class="fixed inset-0 z-40 cursor-default bg-transparent"
      aria-label={videoCards.confirmingDelete
        ? 'Cancel deleting download'
        : 'Close video actions'}
      onclick={videoCards.closeMenus}
    ></button>
  {/if}
  {#each Object.entries(errors).filter(([, message]) => message) as [source, message] (source)}
    <Notice variant="callout" role="status">
      <div class="flex flex-wrap items-center justify-between gap-3">
        <span
          >{source === 'library'
            ? 'Library'
            : source === 'youtube'
              ? 'YouTube'
              : source === 'twitch'
                ? 'Twitch'
                : 'Kick'}: {message}</span
        >
        <Button
          variant="ghost"
          size="sm"
          onclick={() =>
            source === 'library'
              ? void loadLibrary()
              : navigate(
                  source === 'youtube'
                    ? 'YouTube'
                    : source === 'twitch'
                      ? 'Twitch'
                      : 'Kick',
                )}
          >{source === 'library'
            ? 'Retry'
            : 'Open ' +
              (source === 'youtube'
                ? 'YouTube'
                : source === 'twitch'
                  ? 'Twitch'
                  : 'Kick')}</Button
        >
      </div>
    </Notice>
  {/each}
  {#if continuing.length}
    <MediaRow
      label="Continue watching"
      more={libraryContinues || youtubeContinues
        ? () =>
            more(
              ...(libraryContinues ? (['library'] as const) : []),
              ...(youtubeContinues ? (['youtube'] as const) : []),
            )
        : undefined}
    >
      {#each continuing as item (item.id)}
        {#if item.video}
          {@render videoCard(item.video, 'home-continue', true)}
        {:else}
          <LibraryCard
            {item}
            activity={activityOf(item.id)}
            landscape
            asVideo
            playing={isPlaying(item.id)}
            keyPrefix="home-continue"
            open={() => playItem(item, true)}
            details={() => details(item.id, item.kind)}
          />
        {/if}
      {/each}
    </MediaRow>
  {:else if initialLoading.library || initialLoading.youtube}
    <MediaSkeleton
      label="Loading continue watching"
      heading="Continue watching"
      layout="row"
      shape="landscape"
    />
  {/if}
  {#if library.next_up.length || youtube.next_up.length || initialLoading.library || initialLoading.youtube}
    <div class="grid min-w-0 gap-6">
      {#if library.next_up.length}
        <MediaRow
          label="Next up"
          more={full('library', library.next_up)
            ? () => more('library')
            : undefined}
        >
          {#each library.next_up as item (item.id)}
            <LibraryCard
              {item}
              activity={activityOf(item.id)}
              landscape
              asVideo
              playing={isPlaying(item.id)}
              keyPrefix="home-next"
              open={() => playItem(item)}
              details={() => details(item.id, item.kind)}
            />
          {/each}
        </MediaRow>
      {:else if initialLoading.library}
        <MediaSkeleton
          label="Loading library"
          heading="Next up"
          layout="row"
          shape="landscape"
        />
      {/if}
      {#if youtube.next_up.length}
        <MediaRow
          label="YouTube subscriptions"
          more={full('youtube', youtube.next_up)
            ? () => more('youtube')
            : undefined}
        >
          {#each youtube.next_up as video (video.videoId)}
            {@render videoCard(video, 'home-youtube', false)}
          {/each}
        </MediaRow>
      {:else if initialLoading.youtube}
        <MediaSkeleton
          label="Loading YouTube subscriptions"
          heading="YouTube subscriptions"
          layout="row"
          shape="landscape"
        />
      {/if}
    </div>
  {/if}
  {#if streams.length}
    <MediaRow
      label="Live now"
      more={twitchContinues ? () => more('twitch') : undefined}
    >
      {#each streams as stream (stream.id)}
        <LiveCard
          provider={stream.provider}
          streamId={stream.id}
          displayName={stream.name}
          title={stream.title}
          thumbnailUrl={stream.thumbnail}
          thumbnailSrcset={stream.thumbnailSet}
          thumbnailSizes="auto, 350px"
          profileImageUrl={stream.avatar}
          statistics={stream}
          isPlaying={playing.some(
            (media: PlayingMedia) => media.id === stream.id && !media.launching,
          )}
          isLaunching={pending.has(stream.id) ||
            playing.some(
              (media: PlayingMedia) =>
                media.id === stream.id && media.launching,
            )}
          watchDisabled={pending.has(stream.id) ||
            playing.some((media: PlayingMedia) => media.id === stream.id)}
          watchLabel={`Watch ${stream.name}`}
          onWatch={() => void launch({ id: stream.id, title: stream.title })}
        >
          {#snippet badges()}<LiveCardBadge tone={stream.provider}
              >{stream.provider === 'twitch' ? 'Twitch' : 'Kick'} · Live</LiveCardBadge
            >{/snippet}
          {#snippet fallback()}<Radio
              class="absolute inset-0 m-auto size-10 text-accent"
            />{/snippet}
          {#snippet shortcuts()}{/snippet}
          {#snippet metadata()}<div
              class="mt-3 flex items-center gap-2 card-text-[12px] leading-[1.333] text-muted"
            >
              <PlatformIcon
                provider={stream.provider}
                class="size-4 shrink-0"
              />{stream.category ?? ''}
            </div>{/snippet}
        </LiveCard>
      {/each}
    </MediaRow>
  {:else if initialLoading.twitch || initialLoading.kick}
    <MediaSkeleton
      label="Loading live streams"
      heading="Live now"
      layout="row"
      shape="landscape"
    />
  {/if}
  {#each [{ label: 'Watch later', items: library.watch_later }, { label: 'Favorites', items: library.favorites }] as shelf (shelf.label)}
    {#if shelf.items.length}
      <MediaRow
        label={shelf.label}
        more={full('library', shelf.items) ? () => more('library') : undefined}
      >
        {#each shelf.items as item (item.id)}
          <LibraryCard
            {item}
            activity={activityOf(item.id)}
            landscape
            keyPrefix={`home-${shelf.label}`}
            open={() => details(item.id, item.kind)}
            details={() => details(item.id, item.kind)}
          />
        {/each}
      </MediaRow>
    {/if}
  {/each}
  {#if !busy && !hasContent}
    <nav aria-label="Browse media" class="flex flex-wrap gap-2">
      {#each ['Movies', 'Shows', 'Music', 'Discover'] as name (name)}<Button
          variant="ghost"
          onclick={() => navigate(name)}>{name}</Button
        >{/each}
    </nav>
  {/if}
</div>
