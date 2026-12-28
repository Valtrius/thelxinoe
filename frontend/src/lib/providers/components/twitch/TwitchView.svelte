<script lang="ts">
  import MediaSkeleton from '../../../ui/MediaSkeleton.svelte';
  import {
    captureScrollAnchor,
    restoreScrollAnchor,
  } from '../../../scroll-anchor';
  import { LatestRequest } from '../../../latest-request';
  import { tick, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { Copy, ExternalLink, Play, RefreshCw, X } from '@lucide/svelte';
  import { api, normalizeError, rememberStreams } from '../../api';
  import {
    keepTwitchFeed,
    readTwitchFeed,
    twitchPageSize,
  } from '../../feed-reads';
  import { inBackground } from '../../../page-readiness';
  import { createCardGridWheelHandler } from '../../../card-grid-wheel';
  import { scaleCardScope } from '../../../card-grid-zoom';
  import { createLayoutMotion } from '../../../layout-motion';
  import { CardMounting } from '../../../card-mounting.svelte';
  import CardPlaceholder from '../../../ui/CardPlaceholder.svelte';
  import { skipOffscreenCards } from '../../../offscreen-cards';
  import { dismissToastByKey, showToast } from '../../toasts';
  import type {
    AppError,
    AuthState,
    ConnectedAccount,
    SyncStatus,
    TwitchLiveStream,
  } from '../../types';
  import { relativeTime, twitchChatUrl, twitchUrl } from '../../utils';
  import type { PlayingMedia } from '../../../playback';
  import Button from '../../../ui/Button.svelte';
  import EmptyState from '../ui/EmptyState.svelte';
  import ProviderConnection from '../../ProviderConnection.svelte';
  import ProviderAuthProgress from '../../ProviderAuthProgress.svelte';
  import { eyebrowTextClass as eyebrowClass } from '../../../ui/styles';
  import StreamCard from './StreamCard.svelte';

  let {
    admin,
    account,
    syncStatus,
    playerReady,
    activeMedia,
    cardColumns,
    authState,
    clientConfigured,
    dataRevision,
    onAuthStarted,
    onNavigateSettings,
    onAccountChanged,
    onCardColumnsChange,
  }: {
    admin: boolean;
    account?: ConnectedAccount | null;
    syncStatus: SyncStatus;
    playerReady: boolean;
    activeMedia: PlayingMedia[];
    cardColumns: number;
    authState: AuthState;
    clientConfigured: boolean;
    dataRevision: number;
    onAuthStarted: (operationId: string) => void;
    onNavigateSettings: (section: 'twitch' | 'tools') => void;
    onAccountChanged: () => void;
    onCardColumnsChange: (columns: number) => void;
  } = $props();

  let streams = $state<TwitchLiveStream[]>([]);
  let total = $state(0);
  let reading = $state(false);
  let extending = $state(false);
  let extendingFailed = $state(false);
  let loading = $state(true);
  let connecting = $state(false);
  let error = $state<AppError | null>(null);
  let channelInput = $state('');
  let launchingChannel = $state(false);
  let lastSyncErrorFingerprint = $state<string | null>(null);
  let observedDataRevision = $state<number | null>(null);
  let feedScroll = $state<HTMLElement | null>(null);
  const layoutMotion = createLayoutMotion();
  const mounting = new CardMounting(() => streams.length);
  function connectLayoutMotion(node: HTMLElement) {
    feedScroll = node.closest<HTMLElement>('[data-feed-scroll]');
    return layoutMotion.connect(node);
  }
  const pendingChannelLogins = new SvelteSet<string>();
  const requests = new LatestRequest();
  let latest = () => false;
  const activeChannelLogins = $derived(
    new Set(activeMedia.map((media) => media.id.toLowerCase())),
  );
  const launchingChannelLogins = $derived(
    new Set([
      ...pendingChannelLogins,
      ...activeMedia
        .filter((media) => media.launching)
        .map((media) => media.id.toLowerCase()),
    ]),
  );
  const authFailureTitle = $derived.by(() => {
    switch (authState.status) {
      case 'cancelled':
        return 'Twitch sign-in cancelled';
      case 'denied':
        return 'Twitch access denied';
      case 'expired':
        return 'Twitch device code expired';
      default:
        return 'Twitch sign-in failed';
    }
  });
  const snapshotKey = $derived(account?.externalUserId ?? 'disconnected');

  $effect(() => {
    const requestKey = snapshotKey;
    untrack(() => void load(requestKey));
  });

  $effect(() => {
    const revision = dataRevision;
    if (observedDataRevision === null) {
      observedDataRevision = revision;
      return;
    }
    if (revision === observedDataRevision) return;
    observedDataRevision = revision;
    const requestKey = snapshotKey;
    untrack(() => void load(requestKey, true));
  });

  $effect(() => {
    if (account && !playerReady) {
      showToast({
        key: 'twitch-playback-missing',
        tone: 'warning',
        title: 'Playback dependencies missing',
        message: 'Configure the MPV player in Settings to watch channels.',
        actionLabel: 'Player settings',
        onAction: () => onNavigateSettings('tools'),
        durationMs: null,
      });
    } else {
      dismissToastByKey('twitch-playback-missing');
    }
  });

  $effect(() => {
    if (error) {
      showToast({
        key: 'twitch-action-error',
        tone: 'error',
        title: 'Twitch action failed',
        message: error.message,
        detail: error.technical,
        actionLabel: 'Retry snapshot',
        onAction: load,
        durationMs: null,
      });
    } else {
      dismissToastByKey('twitch-action-error');
    }
  });

  $effect(() => {
    const syncError = syncStatus.error;
    if (!syncError) {
      lastSyncErrorFingerprint = null;
      dismissToastByKey('twitch-sync-error');
      return;
    }
    const fingerprint = `${syncError.code}:${syncError.message}:${syncError.technical}`;
    if (fingerprint === lastSyncErrorFingerprint) return;
    lastSyncErrorFingerprint = fingerprint;
    showToast({
      key: 'twitch-sync-error',
      tone: syncStatus.rateLimitedUntil ? 'warning' : 'error',
      title: syncStatus.rateLimitedUntil
        ? 'Twitch rate limit reached'
        : 'Twitch sync failed',
      message: `${syncError.message}${streams.length > 0 ? ` Cached channels remain available. Last good sync ${relativeTime(syncStatus.lastSuccessAt)}.` : ''}`,
      detail: syncError.technical,
      actionLabel: syncStatus.rateLimitedUntil ? null : 'Retry',
      onAction: syncStatus.rateLimitedUntil ? null : sync,
      durationMs: syncStatus.rateLimitedUntil ? null : 10_000,
    });
  });

  async function load(requestKey = snapshotKey, preserveScroll = false) {
    const current = requests.begin();
    latest = current;
    reading = false;
    if (!account) {
      streams = [];
      loading = false;
      return;
    }
    const anchor = preserveScroll
      ? captureScrollAnchor(feedScroll, 'data-stream-id')
      : null;
    loading = streams.length === 0;
    reading = true;
    extendingFailed = false;
    error = null;
    try {
      await readTwitchFeed(
        async (next) => {
          if (requestKey !== snapshotKey || !current()) return;
          const layoutSnapshot = layoutMotion.capture();
          rememberStreams(next.streams);
          ({ streams, total } = next);
          loading = false;
          await tick();
          if (!current()) return;
          restoreScrollAnchor(feedScroll, 'data-stream-id', anchor);
          layoutMotion.play(layoutSnapshot);
        },
        streams.length,
        preserveScroll ? 0 : 30_000,
      );
    } catch (caught) {
      if (current()) error = normalizeError(caught);
    } finally {
      if (current()) loading = reading = false;
    }
  }

  async function more() {
    if (reading || extending || streams.length >= total) return;
    extending = true;
    const current = latest;
    try {
      const next = await inBackground(() =>
        api.twitchStreams(twitchPageSize, streams.length),
      );
      if (!current()) return;
      const known = new Set(streams.map((stream) => stream.streamId));
      const added = next.streams.filter(
        (stream) => !known.has(stream.streamId),
      );
      streams = [...streams, ...added];
      // A page with nothing new ends the list until it is read again.
      total = added.length ? next.total : streams.length;
      keepTwitchFeed({ streams, total });
    } catch (caught) {
      if (current()) {
        extendingFailed = true;
        error = normalizeError(caught);
      }
    } finally {
      extending = false;
    }
  }
  function nearEnd(node: HTMLElement) {
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void more();
      },
      { root: node.closest('[data-feed-scroll]'), rootMargin: '150% 0px' },
    );
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  }

  async function connect() {
    if (connecting) return;
    connecting = true;
    error = null;
    try {
      onAuthStarted(await api.startTwitchAuth());
    } catch (caught) {
      error = normalizeError(caught);
      if (error.category === 'authentication') onAccountChanged();
    } finally {
      connecting = false;
    }
  }

  async function cancelAuth() {
    if (!authState.operationId) return;
    try {
      await api.cancelTwitchAuth(authState.operationId);
    } catch (caught) {
      error = normalizeError(caught);
    }
  }

  async function sync() {
    error = null;
    try {
      await api.syncTwitch();
    } catch (caught) {
      error = normalizeError(caught);
      if (error.category === 'authentication') onAccountChanged();
    }
  }

  async function watch(stream: TwitchLiveStream) {
    const login = stream.login.toLowerCase();
    if (pendingChannelLogins.has(login) || activeChannelLogins.has(login))
      return;
    pendingChannelLogins.add(login);
    try {
      await api.launchTwitch(stream.login);
    } catch (caught) {
      error = normalizeError(caught);
    } finally {
      pendingChannelLogins.delete(login);
    }
  }

  async function watchChannel(event: SubmitEvent) {
    event.preventDefault();
    const channel = channelInput.trim();
    if (!channel || launchingChannel) return;
    launchingChannel = true;
    dismissToastByKey('twitch-channel-error');
    try {
      await api.launchTwitchChannel(channel);
      channelInput = '';
    } catch (caught) {
      const failure = normalizeError(caught);
      showToast({
        key: 'twitch-channel-error',
        tone: 'error',
        title: `Could not play ${channel}`,
        message: failure.message,
        detail: failure.technical,
        durationMs: 10_000,
      });
    } finally {
      launchingChannel = false;
    }
  }

  async function copy(stream: TwitchLiveStream) {
    try {
      await navigator.clipboard.writeText(twitchUrl(stream.login));
    } catch (caught) {
      error = normalizeError(caught);
    }
  }

  async function open(url: string) {
    try {
      await api.openExternal(url);
    } catch (caught) {
      error = normalizeError(caught);
    }
  }

  const handleCardGridWheel = createCardGridWheelHandler({
    kind: 'video',
    anchorAttribute: 'data-stream-id',
    motion: layoutMotion,
    getColumns: () => cardColumns,
    setColumns: (columns) => onCardColumnsChange(columns),
  });
</script>

<div class="flex flex-col">
  {#if account}
    <div
      class="mr-3 flex shrink-0 flex-wrap items-center gap-2 border-b border-line pb-2"
    >
      <form
        class="flex w-full min-w-0 items-center gap-2 sm:w-80"
        onsubmit={watchChannel}
      >
        <label class="sr-only" for="twitch-channel-input">Twitch channel</label>
        <input
          id="twitch-channel-input"
          class="h-8 min-w-0 flex-1 border border-line bg-surface px-3 text-xs text-foreground focus:border-line-strong"
          type="text"
          placeholder="Channel name or Twitch URL"
          autocomplete="off"
          spellcheck="false"
          disabled={launchingChannel}
          bind:value={channelInput}
        />
        <Button
          size="sm"
          class="shrink-0"
          type="submit"
          disabled={launchingChannel || !playerReady || !channelInput.trim()}
        >
          <Play class="size-3.5" />{launchingChannel ? 'Starting…' : 'Watch'}
        </Button>
      </form>
      <span class="ml-auto text-[0.65rem] text-muted">
        {#if syncStatus.isSyncing}{syncStatus.phase}{:else}Updated {relativeTime(
            syncStatus.lastSuccessAt,
          )}{/if}
      </span>
      <Button
        size="sm"
        variant="secondary"
        disabled={syncStatus.isSyncing}
        onclick={sync}
      >
        <RefreshCw
          class={`size-3.5 ${syncStatus.isSyncing ? 'animate-spin' : ''}`}
        />Sync
      </Button>
    </div>
  {/if}

  <div
    use:connectLayoutMotion
    use:scaleCardScope={{ kind: 'video', columns: cardColumns }}
    onwheel={handleCardGridWheel}
    data-sidebar-resize="xy"
    class={['relative pr-3', account && 'pt-3']}
    data-feed-content
  >
    {#if !account}
      {#if authState.status === 'pending'}
        <section
          class="border border-line-strong bg-surface p-6 text-center shadow-panel"
        >
          <p class={eyebrowClass}>DEVICE AUTH / TWITCH</p>
          <h2 class="mt-2 text-xl">
            {authState.phase === 'connecting'
              ? 'Connecting Twitch'
              : 'Enter this code in Twitch'}
          </h2>
          {#if authState.phase !== 'connecting'}
            <button
              type="button"
              class="mt-5 border border-line-strong bg-accent-soft px-8 py-4 font-mono text-3xl tracking-[0.22em] text-accent"
              aria-label="Copy Twitch device code"
              onclick={() =>
                authState.userCode &&
                navigator.clipboard.writeText(authState.userCode)}
              >{authState.userCode ?? 'WAIT'}</button
            >
            <p class="mt-3 text-xs text-muted">
              Approve read-only followed-channel access in the browser.
            </p>
          {/if}
          <ProviderAuthProgress
            label={authState.phase === 'connecting'
              ? 'Finishing sign-in…'
              : 'Waiting for Twitch approval…'}
          />
          {#if authState.message}
            <p role="alert" class="mt-3 text-xs text-muted">
              {authState.message}
            </p>
          {/if}
          {#if authState.phase === 'connecting'}
            <div class="mt-4 flex justify-center">
              <Button variant="ghost" onclick={cancelAuth}
                ><X class="size-3.5" />Cancel</Button
              >
            </div>
          {:else}
            {#if authState.verificationUri}
              <p class="mt-2 font-mono text-[0.65rem] break-all text-muted">
                {authState.verificationUri}
              </p>
              <div class="mt-4 flex flex-wrap justify-center gap-2">
                <Button
                  variant="secondary"
                  onclick={() =>
                    navigator.clipboard.writeText(authState.userCode ?? '')}
                  ><Copy class="size-3.5" />Copy code</Button
                >
                <Button
                  variant="secondary"
                  onclick={() => open(authState.verificationUri ?? '')}
                  ><ExternalLink class="size-3.5" />Open verification page</Button
                >
                <Button variant="ghost" onclick={cancelAuth}
                  ><X class="size-3.5" />Cancel</Button
                >
              </div>
            {/if}
          {/if}
        </section>
      {:else}
        {#if !['idle', 'success'].includes(authState.status)}
          <p role="alert" class="mb-3 text-sm text-muted">
            {authFailureTitle}: {authState.message ??
              'The account was not connected.'}
          </p>
        {/if}
        <ProviderConnection
          provider="twitch"
          {admin}
          configured={clientConfigured}
          onConfigured={onAccountChanged}
          onConnect={connect}
          {connecting}
        />
      {/if}
    {:else if streams.length === 0 && (loading || (syncStatus.isSyncing && !syncStatus.lastSuccessAt))}
      <MediaSkeleton
        label="Loading Twitch live streams"
        layout="feed"
        shape="landscape"
      />
    {:else if streams.length === 0}
      {#if syncStatus.error}
        <EmptyState
          eyebrow="SYNC / TWITCH"
          title={syncStatus.rateLimitedUntil
            ? 'Twitch rate limit reached'
            : syncStatus.error.code.includes('auth')
              ? 'Twitch authorization expired'
              : 'Twitch API unavailable'}
          message={syncStatus.error.message}
          actionLabel="Retry"
          onAction={sync}
        />
      {:else}
        <EmptyState
          eyebrow="FOLLOWED / OFFLINE"
          title="No followed channels are live"
          message="The snapshot contains only followed channels that are live now. It syncs every minute."
          actionLabel="Sync now"
          onAction={sync}
        />
      {/if}
    {:else}
      <div class="pb-4" data-sidebar-resize="y-pos">
        <section
          use:skipOffscreenCards={{ kind: 'video', reach: mounting.reach }}
          data-card-grid
          data-sidebar-resize="media"
          data-sidebar-group
          class="grid items-stretch [contain:layout_style]"
        >
          {#each streams as stream, index (stream.streamId)}
            {#if index < mounting.count}<div
                data-layout-key={`twitch-stream:${stream.streamId}`}
                class="h-full min-w-0"
              >
                <StreamCard
                  {stream}
                  thumbnailSizes={`${Math.ceil(100 / cardColumns)}vw`}
                  playbackReady={playerReady}
                  isPlaying={activeChannelLogins.has(
                    stream.login.toLowerCase(),
                  )}
                  isLaunching={launchingChannelLogins.has(
                    stream.login.toLowerCase(),
                  )}
                  onWatch={watch}
                  onCopy={copy}
                  onOpen={(item) => open(twitchUrl(item.login))}
                  onChat={(item) => open(twitchChatUrl(item.login))}
                />
              </div>{:else}<CardPlaceholder
                key={`twitch-stream:${stream.streamId}`}
                {index}
              />{/if}
          {/each}
        </section>
        <!-- Mounted again after each page, so a list still short of the screen keeps loading. -->
        {#if streams.length < total && !reading && !extending && !extendingFailed}<div
            use:nearEnd
          ></div>{/if}
      </div>
    {/if}
  </div>
</div>
