<script lang="ts">
  import Notice from './ui/Notice.svelte';
  import { Folder } from '@lucide/svelte';
  import { api } from './api';
  import { display } from './display.svelte';
  import { pageData } from './page-data.svelte';
  import { pageList } from './page-list.svelte';
  import { activity, byMedia } from './activity';
  import {
    attention,
    attentionErrors,
    acknowledgeAttention,
  } from './attention';
  import MediaGrid from './ui/MediaGrid.svelte';
  import LibraryCard from './ui/LibraryCard.svelte';
  import CardPlaceholder from './ui/CardPlaceholder.svelte';
  import { CardMounting } from './card-mounting.svelte';
  import MediaSkeleton from './ui/MediaSkeleton.svelte';
  import Skeleton from './ui/Skeleton.svelte';
  import TitleMenu from './title/TitleMenu.svelte';
  import type { TitleStatus } from './title/status';
  import { onDestroy } from 'svelte';
  import Button from './ui/Button.svelte';
  import { emptyClass } from './ui/styles';
  import LibraryScanButton from './LibraryScanButton.svelte';
  import LibraryToolbar from './LibraryToolbar.svelte';
  import { appearance, updateAppearance } from './appearance';
  import {
    filtering,
    libraryViewKey,
    parseLibraryView,
    sortDetail,
    viewQuery,
    type LibraryCounts,
    type LibraryView,
    type SortValues,
    unfiltered,
  } from './library-view';
  let {
    domain,
    admin,
    opened,
    searchQuery,
    collectionId,
    filtersChanged,
  }: {
    domain: 'Movies' | 'Shows';
    admin: boolean;
    /** A card opens its title page. */
    opened: (id: string) => void;
    searchQuery?: string;
    collectionId?: string;
    filtersChanged: (query: string, collection: string) => void;
  } = $props();
  type Item = SortValues & {
    id: string;
    kind: string;
    title: string;
    year: number | null;
    available: boolean;
    watched: boolean;
    artwork_url?: string;
    virtual?: boolean;
    status?: TitleStatus | null;
    ended?: boolean;
  };
  type Page = {
    items: Item[];
    total?: number;
    counts?: LibraryCounts;
    genres?: string[];
  };
  // Each user keeps their sorting and filters.
  const viewKey = $derived(libraryViewKey(domain));
  const shows = $derived(domain === 'Shows');
  const view = $derived<LibraryView>(
    parseLibraryView($appearance.provider_preferences[viewKey], shows),
  );
  const viewParameters = $derived(viewQuery(view, shows));
  const filtered = $derived(filtering(view, shows));
  function viewChanged(next: LibraryView) {
    updateAppearance({
      provider_preferences: { [viewKey]: JSON.stringify(next) },
    });
  }
  // The toolbar edits these ahead of the address, which the list follows.
  let search = $state(''),
    collection = $state('');
  $effect(() => {
    void domain;
    search = searchQuery ?? '';
    collection = collectionId ?? '';
  });
  const listed = pageList<Item, Page>({
    key: () =>
      `/catalog?kind=${domain === 'Movies' ? 'movie' : 'show'}&q=${encodeURIComponent(searchQuery ?? '')}${collectionId ? `&collection=${collectionId}` : ''}${viewParameters ? `&${viewParameters}` : ''}`,
    part: (path, limit, offset) =>
      api<Page>(`${path}&limit=${limit}${offset ? `&offset=${offset}` : ''}`),
    id: (item) => item.id,
    stale: 'catalog',
    cache: 'catalog',
  });
  const items = $derived(listed.items);
  const groups = pageData({
    key: () => (domain === 'Movies' ? '/catalog/collections' : null),
    load: (path) =>
      api<{ items: { id: number; name: string; count: number }[] }>(path),
    stale: 'catalog',
    cache: 'catalog',
  });
  const error = $derived(listed.error || groups.error);
  const mounting = new CardMounting(() => items.length);
  const activityOf = $derived(byMedia($activity));
  const attentionOf = $derived(byMedia($attention));
  let searchTimer: ReturnType<typeof setTimeout>;
  onDestroy(() => clearTimeout(searchTimer));
  function searchChanged() {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => filtersChanged(search, collection), 250);
  }
</script>

<div class="mb-5 flex flex-wrap items-center gap-1.5">
  <LibraryToolbar
    {domain}
    bind:search
    {searchChanged}
    {view}
    {viewChanged}
    counts={listed.result?.counts}
    genres={listed.result?.genres ?? []}
    collections={groups.value?.items ?? []}
    bind:collection
    collectionChanged={() => filtersChanged(search, collection)}
  />{#if listed.loading && !items.length}<Skeleton
      class="ml-1.5 w-16"
    />{:else}<span class="ml-1.5 text-muted">{listed.total} items</span>{/if}
  {#if admin}<div class="ml-auto"><LibraryScanButton {domain} /></div>{/if}
</div>
{#if error}<Notice variant="error" role="alert">{error}</Notice>{/if}
{#if items.length}<MediaGrid
    revision={items.map((i) => i.id).join(',')}
    label={domain}
    reach={mounting.reach}
  >
    {#each items as item, index (item.id)}{#if index < mounting.count}<LibraryCard
          {item}
          activity={activityOf(item.id)}
          attention={attentionOf(item.id)}
          attentionError={attentionOf(item.id)
            .map((entry) => $attentionErrors[entry.id])
            .filter(Boolean)
            .join('\n')}
          onSeen={() => {
            for (const entry of attentionOf(item.id))
              void acknowledgeAttention(entry);
          }}
          open={() => opened(item.id)}
          timezone={display.timezone}
          detail={sortDetail(view.sort, item, display.timezone)}
          >{#snippet menu(
            card,
          )}{#if !item.virtual || (admin && item.kind === 'movie')}<TitleMenu
                bind:open={card.open}
                id={item.virtual ? null : item.id}
                kind={item.kind}
                title={item.title}
                {admin}
                radarr={item.virtual ? item.id : null}
                variant="card"
                changed={() => void listed.refresh()}
              />{/if}{/snippet}</LibraryCard
        >{:else}<CardPlaceholder
          key={`library:${item.id}`}
          {index}
        />{/if}{/each}
  </MediaGrid>
  {#if items.length < listed.total}
    <!-- Mounted again after each read, so a list still short of the screen keeps loading. -->
    {#if listed.extendable}<div {@attach listed.nearEnd}></div>{/if}
    {#if listed.extendError}<Notice variant="error" role="alert"
        >{listed.extendError}<Button
          variant="ghost"
          size="sm"
          onclick={() => void listed.retry()}>Try again</Button
        ></Notice
      >{:else if listed.extending}<MediaSkeleton
        label={`Loading more ${domain.toLowerCase()}`}
      />{/if}
  {/if}
{:else if listed.loading}<MediaSkeleton
    label={`Loading ${domain.toLowerCase()}`}
  />{:else if !error}<section class={emptyClass}>
    <Folder size={42} />
    <h2>
      {search || filtered || collection ? 'No matches' : 'No media yet'}
    </h2>
    {#if search}<p>Try a different search.</p>{:else if filtered}<Button
        variant="secondary"
        size="form"
        onclick={() => viewChanged(unfiltered(view))}>Clear filters</Button
      >{:else if !collection}<p>Imported media will appear here.</p>{/if}
  </section>{/if}
