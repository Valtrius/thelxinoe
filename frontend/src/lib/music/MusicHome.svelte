<script lang="ts">
  import { Music, Play } from '@lucide/svelte';
  import { api } from '../api';
  import { pageData } from '../page-data.svelte';
  import { pageList } from '../page-list.svelte';
  import { activity, byMedia } from '../activity';
  import {
    attention,
    attentionErrors,
    acknowledgeAttention,
  } from '../attention';
  import { showToast } from '../providers/toasts';
  import type { MediaChoice } from '../playback';
  import Button from '../ui/Button.svelte';
  import Notice from '../ui/Notice.svelte';
  import MediaGrid from '../ui/MediaGrid.svelte';
  import LibraryCard from '../ui/LibraryCard.svelte';
  import MediaSkeleton from '../ui/MediaSkeleton.svelte';
  import ContentSkeleton from '../ui/ContentSkeleton.svelte';
  import { emptyClass } from '../ui/styles';
  import TrackList from './TrackList.svelte';
  import TrackDetails from './TrackDetails.svelte';
  import {
    albumTracks,
    catalogQuery,
    listAll,
    plural,
    restOfList,
    trackQueue,
    type MusicItem,
    type MusicPage,
  } from './library';
  import { kindOf, views, type ListSort, type View } from './list-view';

  let {
    view,
    sort,
    query,
    admin,
    counts = $bindable(),
    busy = $bindable(),
    play,
    openArtist,
    openAlbum,
  }: {
    view: View;
    sort: ListSort;
    query?: string;
    admin: boolean;
    counts: Partial<Record<string, number>>;
    busy: boolean;
    play: (choice: MediaChoice) => void;
    openArtist: (id: string) => void;
    openAlbum: (id: string, artist?: string | null) => void;
  } = $props();
  const kind = $derived(kindOf(view));
  const list = pageList<MusicItem>({
    key: () =>
      catalogQuery({
        kind,
        q: query || undefined,
        sort: sort.sort,
        order: sort.order,
        brief: 'true',
      }),
    part: (path, limit, offset) =>
      api<MusicPage>(
        `${path}&limit=${limit}${offset ? `&offset=${offset}` : ''}`,
      ),
    id: (item) => item.id,
    stale: 'catalog',
    cache: 'catalog',
  });
  const totals = views.map(([, , other]) => ({
    kind: other,
    read: pageData({
      key: () => catalogQuery({ kind: other, q: query || undefined, limit: 0 }),
      load: (path) => api<MusicPage>(path),
      stale: 'catalog',
      cache: 'catalog',
    }),
  }));
  $effect(() => {
    counts = Object.fromEntries(
      totals.map(({ kind, read }) => [kind, read.value?.total]),
    );
  });
  $effect(() => {
    busy = list.loading || totals.some(({ read }) => read.loading);
  });
  const error = $derived(
    list.error || totals.map(({ read }) => read.error).find(Boolean),
  );
  // A list of another kind waits off screen until this one arrives.
  const shown = $derived(list.items[0]?.kind === kind ? list.items : []);
  // A track starts with the pages shown and plays on through the whole list,
  // which the queue reads as it plays.
  async function playTrack(track: MusicItem, fileId?: string) {
    const { key: path, items } = list;
    if (path === null) return;
    const complete = items.length >= list.total,
      loaded = trackQueue(items, track);
    if (loaded && (complete || loaded.id === track.id)) {
      const known = loaded.queue!;
      play({
        ...loaded,
        fileId,
        more: complete
          ? undefined
          : (signal) => restOfList(path, known, signal),
      });
      return;
    }
    if (complete) return;
    // A track outside the pages shown takes its place from the whole list.
    const all = await listAll(path).catch(() => items);
    const queue = trackQueue(all.length ? all : items, track);
    if (queue) play({ ...queue, fileId });
  }
  async function playAlbum(album: MusicItem) {
    try {
      const queue = trackQueue(await albumTracks(album.id));
      if (queue) play(queue);
    } catch (e) {
      showToast({
        key: `album:${album.id}`,
        tone: 'error',
        title: album.title,
        message: String(e),
      });
    }
  }
  let detailed = $state<MusicItem | null>(null);

  const activityOf = $derived(byMedia($activity));
  const attentionOf = $derived(byMedia($attention));
  function seen(item: MusicItem) {
    for (const entry of attentionOf(item.id).filter(
      (entry) => entry.target !== 'music' || item.kind === 'album',
    ))
      void acknowledgeAttention(entry);
  }
  const caption = (item: MusicItem) =>
    item.kind === 'artist'
      ? [
          plural(item.album_count ?? 0, 'album'),
          plural(item.track_count ?? 0, 'track'),
        ].join(' · ')
      : [item.artist, item.year].filter(Boolean).join(' · ');
</script>

{#if error}<Notice variant="error" role="alert">{error}</Notice>{/if}
<div data-page-region="music">
  {#if shown.length}
    {#if view === 'tracks'}<TrackList
        tracks={shown}
        play={(track) => void playTrack(track)}
        details={(track) => (detailed = track)}
        openAlbum={(track) => openAlbum(track.parent_id!, track.artist_id)}
        openArtist={(track) => openArtist(track.artist_id!)}
      />{:else}<MediaGrid
        revision={shown.map((i) => i.id).join(',')}
        label={view === 'artists' ? 'Artists' : 'Albums'}
      >
        {#each shown as item (item.id)}<LibraryCard
            {item}
            caption={caption(item)}
            activity={activityOf(item.id)}
            attention={attentionOf(item.id)}
            attentionError={attentionOf(item.id)
              .map((entry) => $attentionErrors[entry.id])
              .filter(Boolean)
              .join('\n')}
            onSeen={() => seen(item)}
            open={() =>
              item.kind === 'artist'
                ? openArtist(item.id)
                : openAlbum(item.id, item.parent_id)}
            >{#snippet menu()}{#if item.kind === 'album'}<button
                  class="grid size-7.5 place-items-center border border-[#ffffff30] bg-[#080b10c9] p-0 text-white"
                  title={`Play ${item.title}`}
                  aria-label={`Play ${item.title}`}
                  onclick={() => void playAlbum(item)}
                  ><Play size={14} fill="currentColor" /></button
                >{/if}{/snippet}</LibraryCard
          >{/each}
      </MediaGrid>{/if}
    {#if shown.length < list.total}
      {#if list.extendable}<div {@attach list.nearEnd}></div>{/if}
      {#if list.extendError}<Notice variant="error" role="alert"
          >{list.extendError}<Button
            variant="ghost"
            size="sm"
            onclick={() => void list.retry()}>Try again</Button
          ></Notice
        >{:else if list.extending}{#if view === 'tracks'}<ContentSkeleton
            label="Loading more tracks"
            class="mt-3"
          />{:else}<MediaSkeleton
            label={`Loading more ${view}`}
            shape="square"
          />{/if}{/if}
    {/if}
  {:else if list.loading}{#if view === 'tracks'}<ContentSkeleton
        label="Loading tracks"
      />{:else}<MediaSkeleton
        label={`Loading ${view}`}
        shape="square"
      />{/if}{:else if !error}<section class={emptyClass}>
      <Music size={42} />
      <h2>{query ? 'No matches' : 'No music yet'}</h2>
      {#if query}<p>Try a different search.</p>{:else}<p>
          Imported music will appear here.
        </p>{/if}
    </section>{/if}
</div>
{#if detailed}<TrackDetails
    track={detailed}
    {admin}
    play={(fileId) => void playTrack(detailed!, fileId)}
    close={() => (detailed = null)}
    changed={() => void list.refresh()}
  />{/if}
