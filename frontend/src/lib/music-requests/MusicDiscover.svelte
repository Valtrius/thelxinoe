<script lang="ts">
  import {
    ArrowRight,
    ChevronDown,
    ChevronRight,
    Disc3,
    LibraryBig,
    Plus,
  } from '@lucide/svelte';
  import { pageData } from '../page-data.svelte';
  import { api, type User } from '../api';
  import { plural } from '../music/library';
  import Button from '../ui/Button.svelte';
  import Notice from '../ui/Notice.svelte';
  import MediaSkeleton from '../ui/MediaSkeleton.svelte';
  import MediaRow, { rowCardSizes } from '../seerr/MediaRow.svelte';
  import AlbumCard from './AlbumCard.svelte';
  import AlbumCover from './AlbumCover.svelte';
  import AlbumSheet from './AlbumSheet.svelte';
  import ArtistPhoto from './ArtistPhoto.svelte';
  import MonitorButton from './MonitorButton.svelte';
  import {
    canRequest,
    lidarr,
    markRequested,
    requestable,
    requestLabel,
    requestMusic,
    scoped,
    type Album,
    type Artist,
    type MusicSearch,
  } from './types';
  let {
    user,
    query,
    searching = $bindable(false),
    settings,
    openArtist,
  }: {
    user: User;
    query: string;
    searching?: boolean;
    settings: () => void;
    openArtist: (id: string) => void;
  } = $props();
  const lidarrRead = pageData({ load: () => lidarr() });
  const service = $derived(lidarrRead.value);
  const feeds = [
    { id: 'missing', label: 'More from your artists' },
    { id: 'similar', label: 'Similar artists' },
    { id: 'trending', label: 'Trending this week' },
  ].map(({ id, label }) => ({
    id,
    label,
    read: pageData({
      key: () =>
        service?.ready
          ? scoped(`/acquisition/music/feeds/${id}`, service)
          : null,
      load: (path, signal) =>
        api<{ items: Album[]; artist?: { name: string } | null }>(
          path,
          'GET',
          undefined,
          signal,
        ),
    }),
  }));
  const term = $derived(query.trim());
  // The term searched for, which waits for the typing to pause.
  let asked = $state(''),
    excludedOpen = $state(false),
    busy = $state<string | null>(null),
    failure = $state(''),
    sheet = $state<Album | null>(null);
  const searchable = $derived(!!service?.ready && term.length >= 2);
  $effect(() => {
    const next = searchable ? term : '';
    const timer = setTimeout(() => (asked = next), 300);
    return () => clearTimeout(timer);
  });
  const search = pageData({
    key: () =>
      asked && asked === term && service
        ? scoped(
            `/acquisition/music/search?term=${encodeURIComponent(asked)}`,
            service,
          )
        : null,
    load: async (path, signal) => {
      const found = await api<MusicSearch>(path, 'GET', undefined, signal);
      excludedOpen = false;
      return found;
    },
  });
  const result = $derived(search.current);
  $effect(() => {
    searching =
      searchable && !search.error && (asked !== term || search.loading);
  });
  const error = $derived(failure || lidarrRead.error || search.error);
  const lists = () => [
    ...feeds.map(({ read }) => read.value?.items ?? []),
    ...(result ? [result.albums, result.matches, result.excluded] : []),
  ];
  async function request(album: Album) {
    if (!service) return;
    busy = album.external_id;
    failure = '';
    try {
      const receipt = await requestMusic(service, album.external_id);
      // The album can appear in several rows and in the results.
      markRequested(lists(), album.external_id, receipt);
    } catch (caught) {
      failure = String(caught);
    } finally {
      busy = null;
    }
  }
</script>

{#snippet card(album: Album, sizes: string)}<AlbumCard
    {album}
    {request}
    {sizes}
    {openArtist}
    open={(album) => (sheet = album)}
    busy={busy === album.external_id}
  />{/snippet}

{#snippet chip(text: string)}<span
    class="inline-flex h-5.5 shrink-0 items-center border border-line px-2 text-[10px] text-muted"
    >{text}</span
  >{/snippet}

{#snippet row(album: Album)}<div
    class="flex items-center gap-3 border-t border-line px-3 py-2.5 first:border-t-0"
  >
    <button
      type="button"
      class="flex min-w-0 flex-1 items-center gap-3 text-left"
      onclick={() => (sheet = album)}
      ><AlbumCover
        src={album.cover}
        title={album.title}
        artist={album.artist}
        small
        sizes="2.5rem"
        class="size-10 shrink-0 border border-line"
      /><span class="min-w-0"
        ><span class="block truncate text-[13px] font-semibold"
          >{album.title}</span
        ><span class="block truncate text-[11px] text-muted"
          >{[album.artist, album.year].filter(Boolean).join(' · ')}</span
        ></span
      ></button
    >{@render chip(album.type ?? 'Album')}
    {#if album.in_library}<span
        class="inline-flex items-center gap-1 text-[11px] text-accent"
        ><LibraryBig size={12} />In library</span
      >{:else if album.request && !requestable(album.request.state)}<span
        class="text-[11px] text-muted">{requestLabel(album.request.state)}</span
      >{:else if album.missing}<span class="text-[11px] text-warning"
        >Missing</span
      >{:else if canRequest(album)}<Button
        variant="secondary"
        size="sm"
        loading={busy === album.external_id}
        aria-label={`Request ${album.title}`}
        onclick={() => void request(album)}><Plus size={14} />Request</Button
      >{/if}
  </div>{/snippet}

{#snippet artistLink(artist: Artist)}<button
    type="button"
    class="flex w-full items-center gap-3 border-t border-line px-3 py-2 text-left first:border-t-0 hover:bg-surface-soft"
    onclick={() => openArtist(artist.id)}
    ><ArtistPhoto src={artist.image} class="size-7.5" /><span class="min-w-0"
      ><span class="block truncate text-xs font-semibold">{artist.name}</span
      ><span class="block truncate text-[10px] text-muted"
        >{[artist.type, artist.disambiguation]
          .filter(Boolean)
          .join(' · ')}</span
      ></span
    ></button
  >{/snippet}

{#if error}<Notice variant="error" role="alert"
    >{error}<Button
      variant="ghost"
      size="sm"
      onclick={() => {
        failure = '';
        void (service ? search : lidarrRead).refresh();
      }}>Try again</Button
    ></Notice
  >{/if}
{#if lidarrRead.loading && !service}<MediaSkeleton
    label="Loading music"
    heading={feeds[0].label}
    layout="poster-row"
    shape="square"
    count={6}
  />{:else if !service || !service.ready}<section
    class="grid min-h-85 place-content-center justify-items-center gap-4 text-center"
  >
    <Disc3 size={35} class="text-muted" />
    <h2 class="text-lg font-semibold">
      {service
        ? 'Lidarr needs acquisition defaults'
        : 'Connect Lidarr to request music'}
    </h2>
    <p class="max-w-110 text-sm leading-6 text-muted">
      {user.role !== 'admin'
        ? 'Your administrator needs to finish setting up Lidarr.'
        : service
          ? 'Choose its root folder and profiles in Media services.'
          : 'Install Lidarr in Media services to get started.'}
    </p>
    {#if user.role === 'admin'}<Button size="form" onclick={settings}
        >Open Media services <ArrowRight size={15} /></Button
      >{/if}
  </section>
{:else if term}
  {#if term.length < 2}<p class="py-8 text-sm text-muted">
      Enter at least two characters.
    </p>{:else if !result}{#if searching}<MediaSkeleton
        label="Loading search results"
        layout="posters"
        shape="square"
      />{/if}{:else if !result.artist && !result.artists.length && !result.matches.length && !result.excluded.length}<p
      class="py-8 text-sm text-muted"
    >
      No results for “{term}”.
    </p>{:else}<div class="grid gap-7">
      {#if result.artist}{@const top = result.artist}
        <section class="flex flex-wrap gap-4" aria-label="Artists">
          <article
            class="flex min-w-0 flex-[999_1_24rem] items-center gap-4.5 border border-line bg-surface p-4 compact:items-start"
            aria-label={top.name}
          >
            <ArtistPhoto src={top.image} class="size-26 compact:size-20" />
            <div class="grid min-w-0 flex-1 gap-2">
              <p
                class="text-[10px] font-semibold tracking-[0.14em] text-accent uppercase"
              >
                Artist · {plural(top.album_count ?? 0, 'album')}
              </p>
              <h2
                class="text-2xl leading-tight font-semibold tracking-tight compact:text-xl"
              >
                {top.name}
              </h2>
              {#if top.type || top.genres.length}<div
                  class="flex flex-wrap gap-1.5"
                >
                  {#each [top.type, ...top.genres.slice(0, 2)].filter(Boolean) as text (text)}{@render chip(
                      text!,
                    )}{/each}
                </div>{/if}
              <div class="mt-1 flex flex-wrap gap-2">
                <Button size="form" onclick={() => openArtist(top.id)}
                  >Open artist<ArrowRight size={15} /></Button
                >
                <MonitorButton artist={top} {service} {user} />
              </div>
            </div>
          </article>
          {#if result.artists.length}<div class="min-w-0 flex-[1_1_12rem]">
              <h3 class="mb-1.5 text-xs font-semibold text-muted">
                Other artists
              </h3>
              <div class="border border-line bg-surface">
                {#each result.artists as artist (artist.id)}{@render artistLink(
                    artist,
                  )}{/each}
              </div>
            </div>{/if}
        </section>
        {#if result.albums.length}<section
            class="grid gap-4"
            aria-label={`Albums by ${top.name}`}
          >
            <h2 class="flex items-baseline gap-2 text-base font-semibold">
              Albums by {top.name}<span class="text-xs font-normal text-muted"
                >{result.albums.length}</span
              >
            </h2>
            <div
              class="grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-x-5 gap-y-7 compact:grid-cols-3 compact:gap-3"
            >
              {#each result.albums as album (album.external_id)}{@render card(
                  album,
                  '(max-width: 720px) 34vw, 12rem',
                )}{/each}
            </div>
          </section>{/if}
      {:else if result.artists.length}<section
          class="grid gap-3"
          aria-label="Artists"
        >
          <h2 class="text-base font-semibold">Artists</h2>
          <div class="border border-line bg-surface">
            {#each result.artists as artist (artist.id)}{@render artistLink(
                artist,
              )}{/each}
          </div>
        </section>{/if}
      {#if result.matches.length || result.excluded.length}{@const label =
          result.artist ? 'Other matches' : 'Albums'}
        <section class="grid gap-3" aria-label={label}>
          <h2 class="text-base font-semibold">{label}</h2>
          <div class="border border-line bg-surface">
            {#each result.matches as album (album.external_id)}{@render row(
                album,
              )}{/each}
            {#if result.excluded.length}<button
                type="button"
                class="flex w-full items-center gap-3 border-t border-line px-3 py-2.5 text-left text-xs font-semibold text-muted first:border-t-0 hover:text-foreground"
                aria-expanded={excludedOpen}
                onclick={() => (excludedOpen = !excludedOpen)}
                >{#if excludedOpen}<ChevronDown size={16} />{:else}<ChevronRight
                    size={16}
                  />{/if}<span class="flex-1"
                  >{plural(result.excluded.length, 'other release')}</span
                >{@render chip('Not requestable')}</button
              >{#if excludedOpen}{#each result.excluded as album (album.external_id)}{@render row(
                    album,
                  )}{/each}{/if}{/if}
          </div>
        </section>{/if}
    </div>{/if}
{:else}
  <div class="grid gap-7">
    {#each feeds as { id, label: name, read } (id)}{@const label = read.value
        ?.artist
        ? `Similar to ${read.value.artist.name}`
        : name}{#if read.value?.items.length}<MediaRow {label}
          >{#each read.value.items as album (album.external_id)}{@render card(
              album,
              rowCardSizes,
            )}{/each}</MediaRow
        >{:else if read.loading}<MediaSkeleton
          label={`Loading ${label}`}
          heading={label}
          layout="poster-row"
          shape="square"
          count={6}
        />{:else if read.error}<Notice variant="error"
          ><strong>{label}</strong>
          <p>{read.error}</p>
          <Button variant="ghost" size="sm" onclick={() => void read.refresh()}
            >Try again</Button
          ></Notice
        >{/if}{/each}
  </div>
{/if}

{#if sheet && service}<AlbumSheet
    album={sheet}
    {service}
    close={() => (sheet = null)}
    openArtist={(id) => {
      sheet = null;
      openArtist(id);
    }}
    requested={(album, request) =>
      markRequested(lists(), album.external_id, request)}
  />{/if}
