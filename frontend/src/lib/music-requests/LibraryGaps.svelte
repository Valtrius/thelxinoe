<script lang="ts">
  import { ArrowRight } from '@lucide/svelte';
  import { api } from '../api';
  import { pageData } from '../page-data.svelte';
  import { inBackground } from '../page-readiness';
  import { showToast } from '../providers/toasts';
  import Button from '../ui/Button.svelte';
  import MediaRow, { rowCardSizes } from '../seerr/MediaRow.svelte';
  import AlbumCard from './AlbumCard.svelte';
  import AlbumSheet from './AlbumSheet.svelte';
  import {
    lidarr,
    markRequested,
    requestMusic,
    scoped,
    type Album,
    type ArtistView,
  } from './types';
  let {
    id,
    discography,
  }: {
    /** The artist's MusicBrainz ID. */
    id: string;
    discography: () => void;
  } = $props();
  let busy = $state<string | null>(null),
    sheet = $state<Album | null>(null);
  // The library page neither waits for it nor needs it: a missing Lidarr or MusicBrainz
  // only hides the row.
  const gaps = pageData({
    key: () => id,
    load: async (artist, signal) => {
      const service = await lidarr();
      if (!service?.ready) return null;
      const view = await inBackground(() =>
        api<ArtistView>(
          scoped(
            `/acquisition/music/artists/${encodeURIComponent(artist)}`,
            service,
          ),
          'GET',
          undefined,
          signal,
        ),
      );
      return {
        service,
        albums: view.albums.filter((album) => !album.in_library),
      };
    },
    background: true,
  });
  const service = $derived(gaps.value?.service);
  const albums = $derived(gaps.value?.albums ?? []);
  async function request(album: Album) {
    if (!service) return;
    busy = album.external_id;
    try {
      markRequested(
        [albums],
        album.external_id,
        await requestMusic(service, album.external_id),
      );
    } catch (caught) {
      showToast({
        key: `request:${album.external_id}`,
        tone: 'error',
        title: album.title,
        message: String(caught),
      });
    } finally {
      busy = null;
    }
  }
</script>

{#if service && albums.length}<MediaRow label="Not in your library"
    >{#snippet action()}<Button variant="ghost" size="sm" onclick={discography}
        >Full discography<ArrowRight size={14} /></Button
      >{/snippet}{#each albums as album (album.external_id)}<AlbumCard
        {album}
        {request}
        sizes={rowCardSizes}
        byArtist={false}
        busy={busy === album.external_id}
        open={(album) => (sheet = album)}
      />{/each}</MediaRow
  >{/if}

{#if sheet && service}<AlbumSheet
    album={sheet}
    {service}
    close={() => (sheet = null)}
    requested={(album, request) =>
      markRequested([albums], album.external_id, request)}
  />{/if}
