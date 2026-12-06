<script lang="ts">
  import type { User } from './api';
  import { routeHref, type AppRoute } from './navigation';
  import type { MediaChoice, PlayingMedia } from './playback';
  import { pages } from './pages';
  import Notice from './ui/Notice.svelte';
  import Button from './ui/Button.svelte';
  import ContentSkeleton from './ui/ContentSkeleton.svelte';
  import MediaSkeleton from './ui/MediaSkeleton.svelte';
  let {
    route,
    user,
    playing,
    play,
    navigate,
    openSettings,
    go,
    updateFilters,
    sessionEnded,
    switchServer,
    profileChanged,
  }: {
    route: AppRoute;
    user: User;
    playing: PlayingMedia[];
    play: (choice: MediaChoice, resolveYoutube?: boolean) => Promise<void>;
    navigate: (name: string) => void;
    openSettings: (name: string, service?: string) => void;
    go: (route: AppRoute, replace?: boolean) => void;
    updateFilters: (route: AppRoute, replace?: boolean) => void;
    sessionEnded: () => void;
    switchServer: (address: string) => Promise<void>;
    profileChanged: (id: string, avatar: string | null) => void;
  } = $props();
  let retry = $state(0);
</script>

{#snippet loading()}
  {#if route.section === 'Settings'}
    <ContentSkeleton label="Loading settings" variant="settings" />
  {:else if route.section === 'Statistics'}
    <ContentSkeleton label="Loading statistics" variant="statistics" />
  {:else if (route.section === 'Discover' && (route.detail || route.artist)) || (['Movies', 'Shows', 'Music'].includes(route.section) && route.item)}
    <ContentSkeleton label="Loading details" variant="detail" />
  {:else}
    <MediaSkeleton
      label={`Loading ${route.section.toLowerCase()}`}
      heading={route.section === 'Home' ? 'Continue watching' : undefined}
      layout={route.section === 'Home'
        ? 'row'
        : route.section === 'Discover'
          ? 'posters'
          : 'grid'}
      shape={route.section === 'Music'
        ? 'square'
        : ['Home', 'YouTube', 'Twitch', 'Kick'].includes(route.section)
          ? 'landscape'
          : 'poster'}
    />
  {/if}
{/snippet}
{#snippet failed(error: unknown)}
  <Notice variant="error" role="alert"
    >{String(error)}
    <Button variant="secondary" size="form" onclick={() => retry++}
      >Retry page</Button
    >
  </Notice>
{/snippet}
{#key retry}
  {#if route.section === 'Home'}
    {#await pages.home()}{@render loading()}{:then { default: Home }}
      <Home
        {user}
        {playing}
        {play}
        {navigate}
        details={(item, kind) =>
          go({
            section: ['artist', 'album', 'track'].includes(kind)
              ? 'Music'
              : ['show', 'season', 'episode'].includes(kind)
                ? 'Shows'
                : 'Movies',
            settings: 'account',
            item,
          })}
      />
    {:catch error}{@render failed(error)}{/await}
  {:else if route.section === 'Settings'}
    {#await pages.settings()}{@render loading()}{:then { default: SettingsPage }}
      <SettingsPage
        {route}
        {user}
        {navigate}
        {openSettings}
        {sessionEnded}
        {switchServer}
        {profileChanged}
      />
    {:catch error}{@render failed(error)}{/await}
  {:else if route.section === 'Discover'}
    {#await pages.discover()}{@render loading()}{:then { default: Discover }}
      <Discover
        {user}
        {play}
        settings={() => openSettings('services')}
        detail={route.detail}
        artist={route.artist}
        showRequests={route.requests}
        searchQuery={route.query}
        searchChanged={(query) =>
          updateFilters({ ...route, query, requests: false })}
        requestsChanged={(requests) =>
          go({
            ...route,
            detail: undefined,
            artist: undefined,
            requests,
            query: undefined,
          })}
        openMedia={(detail) =>
          go({ ...route, detail, artist: undefined, requests: false })}
        openArtist={(artist) =>
          go({ ...route, artist, detail: undefined, requests: false })}
        openLibrary={(item) =>
          go({ section: 'Music', settings: route.settings, item })}
        back={() =>
          go({
            ...route,
            detail: undefined,
            artist: undefined,
            requests: false,
          })}
      />
    {:catch error}{@render failed(error)}{/await}
  {:else if ['Movies', 'Shows'].includes(route.section) && route.item}
    {#await pages.title()}{@render loading()}{:then { default: TitlePage }}
      {#key route.item}<TitlePage
          {user}
          kind={route.section === 'Movies' ? 'movie' : 'show'}
          mediaId={route.item}
          backLabel={`Back to ${route.section === 'Movies' ? 'movies' : 'shows'}`}
          back={() => {
            const grid = { ...route, item: undefined, ancestors: undefined };
            // Returning through history restores where the grid was scrolled.
            if (history.state?.from === routeHref(grid)) history.back();
            else go(grid);
          }}
          {play}
          openTitle={(detail) =>
            go({ section: 'Discover', settings: route.settings, detail })}
        />{/key}
    {:catch error}{@render failed(error)}{/await}
  {:else if route.section === 'Music'}
    {#await pages.music()}<div class="p-6 narrow:p-4 compact:p-3">
        {@render loading()}
      </div>{:then { default: MusicSection }}
      <MusicSection {route} {user} {play} {go} {updateFilters} />
    {:catch error}{@render failed(error)}{/await}
  {:else if route.section === 'Movies' || route.section === 'Shows'}
    {#key route.section}
      {#await pages.library()}{@render loading()}{:then { default: LibraryView }}
        <LibraryView
          domain={route.section}
          admin={user.role === 'admin'}
          searchQuery={route.query}
          collectionId={route.collection}
          filtersChanged={(query, collection) =>
            updateFilters({ ...route, query, collection })}
          opened={(item) => go({ ...route, item })}
        />
      {:catch error}{@render failed(error)}{/await}
    {/key}
  {:else if route.section === 'On this device'}
    {#await pages.device()}{@render loading()}{:then { default: DevicePage }}
      <DevicePage {play} />
    {:catch error}{@render failed(error)}{/await}
  {:else if route.section === 'Statistics'}
    {#await pages.statistics()}{@render loading()}{:then { default: StatisticsView }}
      <StatisticsView
        {user}
        filters={route}
        filtersChanged={(filters) =>
          updateFilters({ ...route, ...filters }, false)}
      />
    {:catch error}{@render failed(error)}{/await}
  {:else}
    {#await pages.providers()}{@render loading()}{:then { default: ProviderView }}
      <ProviderView
        admin={user.role === 'admin'}
        provider={route.section.toLowerCase() as 'youtube' | 'twitch' | 'kick'}
        userId={user.id}
        watchlistId={route.watchlist}
        watchlistChanged={(watchlist, previous) => {
          // Back must restore the list that was open at the plain YouTube URL.
          if (route.watchlist === undefined && previous !== null)
            updateFilters({ ...route, watchlist: previous }, true);
          updateFilters({ ...route, watchlist }, false);
        }}
        {playing}
        {play}
        settings={(name) =>
          openSettings(
            name === 'providers' && user.role !== 'admin' ? 'online' : name,
          )}
      />
    {:catch error}{@render failed(error)}{/await}
  {/if}
{/key}
