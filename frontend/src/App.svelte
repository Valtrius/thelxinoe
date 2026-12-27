<script lang="ts">
  import { compactViewport } from './lib/responsive';
  import { hasNativeAccess } from './lib/services/presentation';
  import Notice from './lib/ui/Notice.svelte';
  import FormField from './lib/ui/FormField.svelte';
  import { formControlClass } from './lib/ui/styles';
  import AuthLayout from './lib/ui/AuthLayout.svelte';
  import Button from './lib/ui/Button.svelte';
  import SignIn from './lib/SignIn.svelte';
  import Recovery from './lib/Recovery.svelte';
  import DesktopApproval from './lib/DesktopApproval.svelte';
  import AuthVerification from './lib/AuthVerification.svelte';
  import {
    cancelVerification,
    errorMessage,
    type AuthOptions,
  } from './lib/authentication';
  import { statsClass } from './lib/ui/styles';
  import { onMount, tick, untrack } from 'svelte';
  import { SvelteMap, SvelteURL } from 'svelte/reactivity';
  import {
    pages,
    players,
    prefetchVideoPlayer,
    preloadFirstPage,
    preloadPage,
  } from './lib/pages';
  import { dockReveal, playerFrameReveal } from './lib/player-reveal';
  import FeatureOutlet from './lib/FeatureOutlet.svelte';
  import PageLoading from './lib/ui/PageLoading.svelte';
  import SelectMenu from './lib/ui/SelectMenu.svelte';
  import { PageTransition, pageIdentity } from './lib/page-transition';
  import {
    allowedRoute,
    readRoute,
    routeHref,
    sectionRoute,
    homeRoute,
    type AppRoute,
  } from './lib/navigation';
  import { captureSession, invalidateSession } from './lib/session';
  import { publish } from './lib/server-events.svelte';
  import Sidebar from './lib/ui/Sidebar.svelte';
  import SectionIcon from './lib/ui/SectionIcon.svelte';
  import Drawer from './lib/ui/Drawer.svelte';
  import { connectAttention, refreshAttention } from './lib/attention';
  import { setActivityConnected } from './lib/activity';
  import WindowTitlebar from './lib/ui/WindowTitlebar.svelte';
  import {
    appearance,
    appearanceError,
    loadAppearance,
    refreshAppearance,
    updateAppearance,
    resetAppearance,
    acceptAppearance,
    type Appearance,
  } from './lib/appearance';
  import { createSidebarMotion, sidebarLayout } from './lib/sidebar-motion';
  import { syncMediaLayouts } from './lib/card-grid-zoom';
  import { createLayoutMotion, settleLayoutMotions } from './lib/layout-motion';
  import { createCardGridWheelHandler } from './lib/card-grid-wheel';
  import { scrollWithMotion } from './lib/motion';
  import { get } from 'svelte/store';
  const mediaMotion = createLayoutMotion();
  let pageLoading = $state<HTMLElement | null>(null);
  const pageTransition = new PageTransition(
    (surface) => (pageLoading = surface),
  );
  let pendingRoute: AppRoute | undefined;
  function zoomWheel(node: HTMLElement) {
    const wheel = createCardGridWheelHandler({
      kind: 'poster',
      anchorAttribute: 'data-layout-key',
      motion: mediaMotion,
      getColumns: () => get(appearance).poster_columns,
      setColumns: (poster_columns) => updateAppearance({ poster_columns }),
    });
    const handle = (event: WheelEvent) => {
      if (!providerPage && section !== 'Music') wheel(event);
    };
    node.addEventListener('wheel', handle, { passive: false });
    return { destroy: () => node.removeEventListener('wheel', handle) };
  }
  let shell = $state<HTMLDivElement | null>(null);
  let main = $state<HTMLElement | null>(null);
  let workspace = $state<HTMLElement | null>(null);
  let stopScrollRestoration = () => {};
  let workspaceHeight = $state(0);
  let pinnedPlayerHeight = $state(0);
  let mobileNavOpen = $state(false);
  const compact = $derived(compactViewport.current);
  $effect(() => {
    if (!compact) mobileNavOpen = false;
  });
  // The pinned player is out of flow, so the page is padded by its current
  // height. The reveal transition animates that height while opening and
  // closing; the padding follows it frame by frame and snaps with resizes.
  function pinnedPlayer(node: HTMLElement) {
    const observer = new ResizeObserver(() => {
      pinnedPlayerHeight = node.clientHeight;
    });
    observer.observe(node);
    return {
      destroy() {
        observer.disconnect();
        pinnedPlayerHeight = 0;
      },
    };
  }
  let route = $state<AppRoute>({ ...homeRoute });
  const section = $derived(route.section);
  const settingsSection = $derived(route.settings);
  const sidebarMotion = createSidebarMotion();
  const collapsed = $derived(compact ? false : $appearance.sidebar_collapsed);
  async function toggleSidebar() {
    const animate = sidebarMotion.capture(shell, main);
    settleLayoutMotions();
    updateAppearance({ sidebar_collapsed: !$appearance.sidebar_collapsed });
    await tick();
    syncMediaLayouts();
    animate();
  }
  import DesktopVersion from './lib/DesktopVersion.svelte';
  import WebUpdateReload from './lib/WebUpdateReload.svelte';
  import ToastViewport from './lib/providers/components/ui/ToastViewport.svelte';
  import { connectDesktopUpdates } from './lib/desktop-updates';
  import { connectTools } from './lib/providers/tools-events';
  import { musicQueue } from './lib/media-state';
  import { invoke } from '@tauri-apps/api/core';
  import type { MediaChoice } from './lib/playback';
  import { display, resetDisplay } from './lib/display.svelte';
  import {
    connectNativePlayback,
    launchingMedia,
    launchVideo,
    nativeRuns,
  } from './lib/native-playback';
  import { musicPlayer } from './lib/music/player.svelte';
  import { forgetMusic, saveMusic, savedMusic } from './lib/music/resume';
  import { dismissToastByKey, showToast } from './lib/providers/toasts';
  import { youtubeVideoIdFromInput } from './lib/providers/youtube-video-input';
  import { captureSharedYoutubeVideo } from './lib/providers/youtube-share';
  import SharedVideo from './lib/providers/components/youtube/SharedVideo.svelte';
  import { forgetSeerrStatus } from './lib/seerr/status';
  import { playbackProgress } from './lib/providers/youtube-progress';
  import { deviceCopies } from './lib/device-copies/copies.svelte';
  import DownloadDock from './lib/device-copies/DownloadDock.svelte';
  import {
    providers,
    loadProviders,
    providerEnabled,
  } from './lib/providers/availability';
  let playing = $state<MediaChoice | null>(null);
  // The music dock's queue. It stays through page changes and, on desktop,
  // beside MPV videos.
  let music = $state<MediaChoice | null>(null);
  let dockHeight = $state(0);
  let downloadsHeight = $state(0);
  // Counts music launches, so one still loading the dock can be superseded.
  let musicLaunch = 0;
  // Desktop videos play in their own MPV windows; `playing` is the page's
  // video player.
  const pagePlaying = $derived(
    desktop
      ? [
          ...[...launchingMedia].map((id) => ({ id, launching: true })),
          ...[...nativeRuns.values()]
            .filter((view) => !launchingMedia.has(view.media_id))
            .map((view) => ({
              id: view.media_id,
              launching: !view.music && !view.video_ready,
            })),
        ]
      : playing
        ? [{ id: playing.id, launching: false }]
        : [],
  );
  const playingMedia = $derived([
    ...pagePlaying,
    ...(musicPlayer.current
      ? [{ id: musicPlayer.current.id, launching: false }]
      : []),
  ]);
  import { Menu } from '@lucide/svelte';
  import {
    api,
    ApiError,
    Events,
    type User,
    desktop,
    initializeTransport,
    changeServer,
    serverUrl,
    clientApi,
  } from './lib/api';
  let loading = $state(true),
    setup = $state(false),
    user = $state<User | null>(null),
    error = $state(''),
    connected = $state(false),
    // The server can't be reached; this device's copies still play.
    offline = $state(false);
  let authOptions = $state<AuthOptions | null>(null);
  let recoveryToken = $state(
    new URL(location.href).hash.startsWith('#recovery=')
      ? new URL(location.href).hash.slice(10)
      : '',
  );
  let desktopRequest = $state(
    new URLSearchParams(location.search).get('desktop') ?? '',
  );
  const signInError =
    new URLSearchParams(location.search).get('auth_error') ?? '';
  captureSharedYoutubeVideo();
  const providerPage = $derived(
    ['YouTube', 'Twitch', 'Kick'].includes(section),
  );
  let unsavedChanges = $state(false);
  let events: Events | undefined;
  let navigationReady = $state(false);
  function savedRoute(current: User): AppRoute {
    let saved: AppRoute = { ...homeRoute };
    try {
      const value = JSON.parse(
        localStorage.getItem(
          `thelxinoe:${serverUrl()}:${current.id}:navigation`,
        ) ?? 'null',
      );
      if (value)
        saved = sectionRoute(
          value.section,
          value.settingsSection === 'updates'
            ? desktop
              ? 'connection'
              : current.role === 'admin'
                ? 'server'
                : 'account'
            : value.settingsSection,
        );
    } catch {
      /* Ignore obsolete device navigation. */
    }
    return readRoute(new URL(location.href), saved);
  }
  function restoreNavigation() {
    if (!user) return;
    route = allowedRoute(savedRoute(user), user, desktop, $providers);
    writeLocation(route, true);
    music ??= savedMusic(user.id);
    navigationReady = true;
  }
  $effect(() => {
    if (!navigationReady || !user) return;
    localStorage.setItem(
      `thelxinoe:${serverUrl()}:${user.id}:navigation`,
      JSON.stringify({ section, settingsSection }),
    );
    const allowed = allowedRoute(route, user, desktop, $providers);
    if (routeHref(allowed) !== routeHref(route)) go(allowed, true);
    document.title = `${section} · Thelxinoe`;
  });
  // The queue comes back when this device opens the app again, until the dock
  // is closed. Playing, its place is saved every five seconds.
  const musicUser = $derived(navigationReady ? user?.id : undefined);
  const musicList = $derived(musicPlayer.state?.queue);
  const musicPlace = $derived.by(() => {
    const state = musicPlayer.state;
    return (
      state &&
      [
        state.index,
        state.repeat,
        state.shuffle,
        state.loading,
        state.finished,
        state.paused ? state.position : Math.floor(state.position / 5),
      ].join()
    );
  });
  $effect(() => {
    void musicList;
    void musicPlace;
    if (!musicUser) return;
    if (!music) {
      forgetMusic(musicUser);
      return;
    }
    const state = untrack(() => musicPlayer.state);
    const queue = musicPlayer.queue;
    if (state && queue) saveMusic(musicUser, state, queue);
  });
  const attentionUserId = $derived(user?.id);
  $effect(() => {
    const id = attentionUserId;
    if (id) return connectAttention(id);
  });
  // Desktop videos play in MPV; only the browser needs the video player.
  $effect(() => {
    if (attentionUserId && !desktop) void prefetchVideoPlayer();
  });
  let serverAddress = $state('');
  let updateRequired = $state('');
  async function act(fn: () => Promise<void>) {
    error = '';
    try {
      await fn();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }
  async function checkServer() {
    updateRequired = '';
    // Read beside the version check; the answers only count once it passes.
    const state = api<{ setup_required: boolean }>('/setup');
    const methods = api<AuthOptions>('/auth/methods').catch(() => null);
    state.catch(() => {});
    const contract = await api<{
      api_version: number;
      api_min?: number;
      api_max?: number;
    }>('/health');
    if (
      !Number.isInteger(contract.api_version) ||
      (contract.api_min ?? contract.api_version) > clientApi ||
      (contract.api_max ?? contract.api_version) < clientApi
    ) {
      updateRequired =
        'This client cannot use the server’s API version. Update the client or connect to a compatible server.';
      return false;
    }
    setup = (await state).setup_required;
    if (!setup) authOptions = await methods;
    return true;
  }
  async function boot() {
    loading = true;
    let reconnecting = false;
    for (;;) {
      try {
        await initializeTransport();
        serverAddress = serverUrl();
        // The session is read beside the server checks, which decide whether it counts.
        const session = api<{ user: User }>('/auth/me').then(
          ({ user }) => user,
          (e) => {
            if (!(e instanceof ApiError) || e.status !== 401) throw e;
            return null;
          },
        );
        session.catch(() => {});
        if (!(await checkServer())) break;
        const current = setup ? null : await session;
        if (current && returnToService(current)) return;
        if (current) preloadFirstPage(savedRoute(current));
        // Everything the session shows is read after the event cursor, so the
        // first connection replays any change those reads missed.
        if (current) await startEvents();
        if (current) display.timezone = current.timezone;
        user = current;
        if (user) {
          openDeviceCopies(user);
          await Promise.all([
            loadAppearance(user.id),
            loadDisplayPreferences(),
            loadProviders(),
          ]);
          restoreNavigation();
        }
      } catch (e) {
        if (
          (e instanceof ApiError && e.code === 'maintenance') ||
          (reconnecting && (!(e instanceof ApiError) || e.status >= 500))
        ) {
          reconnecting = true;
          await new Promise((resolve) => setTimeout(resolve, 1000));
          continue;
        }
        const unreachable = !(e instanceof ApiError) || e.status >= 500;
        if (unreachable && !desktop && (await deviceCopies.openOffline())) {
          offline = true;
          void awaitServer();
        } else if (!(e instanceof ApiError) && !desktop)
          location.replace('/offline.html');
        else error = String(e);
      }
      break;
    }
    loading = false;
  }
  function openDeviceCopies(current: User) {
    if (!desktop)
      void deviceCopies
        .open({ server: location.origin, user: current.id })
        .catch(() => {});
  }
  // Back online, the app opens once nothing plays from this device.
  async function awaitServer() {
    while (offline) {
      await new Promise((resolve) => setTimeout(resolve, 10000));
      if (!offline || playing) continue;
      try {
        await api('/health');
      } catch {
        continue;
      }
      offline = false;
      await boot();
    }
  }
  async function loadDisplayPreferences() {
    const ownsSession = captureSession();
    const value = await api<{
      timezone: string;
      time_format: '12h' | '24h';
    }>('/me/preferences');
    if (!ownsSession()) return;
    display.timezone = value.timezone;
    display.timeFormat = value.time_format;
  }
  function startEvents() {
    const ownsSession = captureSession();
    events?.close();
    // Players report every few seconds, repeating their state while it holds.
    const playbackStates = new SvelteMap<string, string>();
    events = new Events(
      (event) => {
        if (!ownsSession()) return;
        // A report that repeats its session's state only moves a position. It
        // moves a playing video's card in place; lists reload when playback
        // pauses or stops.
        const playback =
          event.kind === 'playback.changed'
            ? (event.payload as { id?: string; state?: string })
            : undefined;
        const progressReport =
          !!playback &&
          (playback.state === 'playing' ||
            (!!playback.id &&
              playbackStates.get(playback.id) === playback.state));
        if (playback?.id && playback.state) {
          if (playback.state === 'stopped') playbackStates.delete(playback.id);
          else playbackStates.set(playback.id, playback.state);
        }
        if (event.kind === 'preferences.changed') {
          const preference = event.payload as {
            timezone: string;
            time_format: '12h' | '24h';
          };
          display.timezone = preference.timezone;
          display.timeFormat = preference.time_format;
        }
        publish(event, progressReport);
        if (
          ['online.configuration.changed', 'server.reconnected'].includes(
            event.kind,
          )
        )
          void loadProviders().catch((e) => (error = String(e)));
        const progress =
          event.kind === 'playback.changed'
            ? playbackProgress(
                event.payload as Parameters<typeof playbackProgress>[0],
              )
            : null;
        if (progress)
          window.dispatchEvent(
            new CustomEvent('thelxinoe-youtube-progress', { detail: progress }),
          );
        if (event.kind === 'appearance.changed')
          acceptAppearance(
            (event.payload as { appearance: Appearance }).appearance,
          );
        // The server recomputes attention after every change and notifies affected users.
        if (['attention.changed', 'server.reconnected'].includes(event.kind))
          void refreshAttention();
        if (['stack.changed', 'server.reconnected'].includes(event.kind))
          forgetSeerrStatus();
        if (
          event.kind === 'preferences.changed' ||
          event.kind === 'server.settings.changed' ||
          event.kind === 'account.profile.changed'
        ) {
          if (event.kind === 'server.settings.changed')
            void loadDisplayPreferences().catch((e) => (error = String(e)));
          const userId = user?.id;
          void api<{ user: User }>('/auth/me')
            .then((result) => {
              if (user?.id === userId) user = result.user;
            })
            .catch((e) => (error = String(e)));
        }
      },
      (value) => {
        if (!ownsSession()) return;
        connected = value;
        setActivityConnected(value);
        if (value && user) void refreshAppearance(user.id);
      },
    );
    const prepared = events.prepare();
    void events.connect();
    return prepared;
  }
  async function prepareSignIn(address: string) {
    teardownSession();
    if (desktop) {
      await changeServer(address);
      serverAddress = serverUrl();
    }
    return checkServer();
  }
  async function signedIn(current: User) {
    setup = false;
    if (returnToService(current)) return;
    preloadFirstPage(savedRoute(current));
    // The shell, and its first page, render and read their data as soon as
    // `user` is set: capture the event cursor before that.
    await startEvents();
    display.timezone = current.timezone;
    user = current;
    openDeviceCopies(current);
    await Promise.all([
      loadAppearance(user.id),
      loadDisplayPreferences(),
      loadProviders(),
    ]);
    restoreNavigation();
  }
  function returnToService(current: User) {
    const kind = new URLSearchParams(location.search).get('service');
    if (!desktop && current.role === 'admin' && hasNativeAccess(kind)) {
      location.replace(`/services/${kind}`);
      return true;
    }
    return false;
  }
  // The session ends when the server ends it. Until then its cookie, or the
  // desktop's stored credential, still signs in, so this window stays in it.
  async function logout() {
    error = '';
    mobileNavOpen = false;
    try {
      await api('/auth/logout', 'POST');
    } catch (caught) {
      // A 401 means the server holds no session to end.
      if (!(caught instanceof ApiError && caught.status === 401)) {
        error = `Couldn't sign out: ${errorMessage(caught)}`;
        return;
      }
    }
    if (user) forgetMusic(user.id);
    teardownSession();
    void deviceCopies.close(true);
  }
  // Ending this browser's own session signs it out, like signing out does.
  function sessionRevoked() {
    teardownSession();
    void deviceCopies.close(true);
  }
  function teardownSession() {
    void deviceCopies.close(false);
    pageTransition.cancel();
    pendingRoute = undefined;
    stopScrollRestoration();
    cancelVerification();
    invalidateSession();
    navigationReady = false;
    resetAppearance();
    playing = null;
    music = null;
    user = null;
    events?.close();
    events = undefined;
    connected = false;
    unsavedChanges = false;
    mobileNavOpen = false;
    route = { ...homeRoute };
    resetDisplay();
  }
  function writeLocation(
    destination: AppRoute,
    replace: boolean,
    scroll = 0,
    from?: string,
  ) {
    const url = new SvelteURL(location.href);
    url.searchParams.delete('section');
    url.searchParams.delete('youtube_link');
    url.hash = routeHref(destination);
    // `from` lets a page's own Back button return through history, restoring
    // the scroll position its previous page left.
    history[replace ? 'replaceState' : 'pushState'](
      {
        thelxinoeRoute: !replace || history.state?.thelxinoeRoute,
        scroll,
        from: replace ? history.state?.from : from,
      },
      '',
      url,
    );
  }
  function go(
    destination: AppRoute,
    replace = false,
    preserveWorkspace = false,
  ) {
    if (!user) return;
    const next = allowedRoute(destination, user, desktop, $providers);
    if (routeHref(next) === routeHref(pendingRoute ?? route)) return;
    stopScrollRestoration();
    const scroll = pageScroller()?.scrollTop ?? 0;
    const preserveScroll =
      (route.section === 'Settings' &&
        next.section === 'Settings' &&
        !next.workflow) ||
      (musicHome(route) && musicHome(next));
    history.replaceState({ ...history.state, scroll }, '', location.href);
    writeLocation(
      next,
      replace,
      preserveWorkspace || preserveScroll ? scroll : 0,
      routeHref(route),
    );
    if (!preserveWorkspace) {
      mobileNavOpen = false;
      unsavedChanges = false;
      error = '';
    }
    showRoute(
      next,
      preserveWorkspace || preserveScroll ? scroll : 0,
      !preserveWorkspace && !preserveScroll,
      !preserveWorkspace,
    );
  }
  const musicHome = (page: AppRoute) => page.section === 'Music' && !page.item;
  // Music scrolls inside its page, beside its sidebar.
  const pageScroller = () =>
    workspace?.querySelector<HTMLElement>('[data-music-scroll]') ?? workspace;
  function showRoute(
    next: AppRoute,
    scroll: number,
    focus: boolean,
    animate = true,
  ) {
    stopScrollRestoration();
    const changesPage = pageIdentity(next) !== pageIdentity(route);
    pendingRoute = next;
    if (!animate || !changesPage || !navigationReady) {
      pageTransition.cancel();
      route = next;
      pendingRoute = undefined;
      if (animate) void restoreWorkspace(scroll, focus);
      return;
    }
    const preloaded = preloadPage(next).catch(() => {});
    // The next page mounts while the previous one leaves. Input from the click
    // on means the reader has taken over from restoring a saved position.
    const input = new AbortController();
    let tookOver = false;
    if (scroll > 0)
      for (const event of ['wheel', 'pointerdown', 'touchstart', 'keydown'])
        window.addEventListener(event, () => (tookOver = true), {
          passive: true,
          signal: input.signal,
        });
    void pageTransition
      .change(
        async () => {
          route = next;
          await preloaded;
          await tick();
          syncMediaLayouts();
        },
        async () => {
          input.abort();
          if (!tookOver) await restoreWorkspace(scroll, focus);
        },
        route.section === 'Settings' && next.section === 'Settings'
          ? route.settings === 'services' && next.settings === 'services'
            ? 'service'
            : 'settings'
          : musicHome(route) && musicHome(next)
            ? 'music'
            : route.section === 'Music' && next.section === 'Music'
              ? 'music-page'
              : undefined,
      )
      .then((completed) => {
        if (completed && pendingRoute === next) pendingRoute = undefined;
      })
      .catch((caught) => {
        error = String(caught);
      })
      .finally(() => input.abort());
  }
  function updateFilters(destination: AppRoute, replace = true) {
    go(destination, replace, true);
  }
  // A page on its way out no longer decides where to go.
  const pageIsCurrent = () =>
    !pendingRoute || pageIdentity(pendingRoute) === pageIdentity(route);
  async function restoreWorkspace(scroll: number, focus = false) {
    stopScrollRestoration();
    const destination = route;
    let cancelled = false;
    let observer: ResizeObserver | undefined;
    const events = new AbortController();
    const stop = () => {
      cancelled = true;
      observer?.disconnect();
      events.abort();
    };
    stopScrollRestoration = stop;
    // Any input means the reader has taken over. Listen on the window: after
    // navigation, focus sits outside the scroller.
    if (scroll > 0 && pageScroller())
      for (const event of ['wheel', 'pointerdown', 'touchstart', 'keydown'])
        window.addEventListener(event, stop, {
          passive: true,
          signal: events.signal,
        });
    await preloadPage(destination).catch(() => {});
    if (cancelled || routeHref(destination) !== routeHref(route)) return;
    await tick();
    if (cancelled) return;
    const scroller = pageScroller();
    if (scroller) {
      // Pages load their content after they mount: keep the saved position
      // until enough of it has rendered, the reader scrolls, or a few seconds pass.
      const content =
        destination.section === 'Settings'
          ? scroller.querySelector('.settings-layout')
          : scroller.querySelector(
              '[data-page-content], [data-page-region="music-page"]',
            );
      if (scroll > 0 && content) {
        observer = new ResizeObserver(() => {
          scroller.scrollTop = scroll;
          if (scroller.scrollTop >= scroll) stop();
        });
        observer.observe(content);
        setTimeout(stop, 5000);
      } else stop();
      scroller.scrollTop = scroll;
    } else stop();
    if (focus) {
      const navigationDrawer = document.getElementById('mobile-navigation');
      if (
        navigationDrawer instanceof HTMLDialogElement &&
        navigationDrawer.open
      )
        await new Promise<void>((resolve) =>
          navigationDrawer.addEventListener('close', () => resolve(), {
            once: true,
          }),
        );
      if (routeHref(destination) !== routeHref(route)) return;
      const target = compact
        ? main?.querySelector<HTMLElement>('header h1')
        : main;
      if (target) {
        target.tabIndex = -1;
        target.focus({ preventScroll: true });
      }
    }
  }
  async function navigate(name: string) {
    mobileNavOpen = false;
    go(sectionRoute(name, settingsSection));
  }
  function openSettings(name: string, service?: string) {
    go({ ...sectionRoute('Settings', name), service });
  }
  async function switchServer(address: string) {
    teardownSession();
    await changeServer(address);
    await boot();
  }
  function playYoutubeLink(event: MouseEvent) {
    if (
      !user ||
      !$providers.youtube ||
      event.defaultPrevented ||
      event.button !== 0 ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      event.altKey ||
      !(event.target instanceof Element)
    )
      return;
    const link = event.target.closest('a[href]');
    if (!(link instanceof HTMLAnchorElement) || link.hasAttribute('download'))
      return;
    const videoId = youtubeVideoIdFromInput(link.href);
    if (!videoId) return;
    event.preventDefault();
    void playMedia(
      {
        id: `youtube:${videoId}`,
        title:
          link.dataset.playbackTitle ||
          link.textContent?.trim() ||
          'YouTube video',
        position: 0,
      },
      true,
    );
  }
  // The desktop window opens no tabs of its own; new-tab links go to the browser.
  function openExternalLink(event: MouseEvent) {
    if (
      !desktop ||
      event.defaultPrevented ||
      !(event.target instanceof Element)
    )
      return;
    const link = event.target.closest('a[href][target="_blank"]');
    if (!(link instanceof HTMLAnchorElement)) return;
    event.preventDefault();
    invoke('open_external_url', { value: link.href }).catch((e) =>
      showToast({
        key: 'external-link',
        tone: 'error',
        title: 'Could not open link',
        message: String(e),
      }),
    );
  }
  async function playMedia(choice: MediaChoice, resolveYoutube = false) {
    if (!providerEnabled(choice.id)) return;
    if (choice.kind === 'track') {
      const launch = ++musicLaunch;
      const owned = captureSession();
      // The dock slides in with its controls already there.
      await players.music().catch(() => {});
      // A browser video, a later track or a new session came first.
      if (launch !== musicLaunch || !owned()) return;
      // Music plays in the dock on every platform. In the browser it takes
      // the page's video player with it; desktop videos run in MPV beside it.
      if (!desktop) playing = null;
      music = musicQueue(choice);
      return;
    }
    if (desktop) return launchDesktopVideo(choice, resolveYoutube);
    musicLaunch++;
    music = null;
    await act(async () => {
      playing = resolveYoutube ? { ...choice, resolveYoutube: true } : choice;
      // The page's own player opens above its content. Compact layouts pin it
      // to the screen instead, so the page keeps its scroll position there.
      if (!compact) {
        await tick();
        if (workspace) scrollWithMotion(workspace, { top: 0 });
      }
    });
  }
  // A video opens its own MPV window. Its card shows it starting; nothing opens
  // in the page.
  async function launchDesktopVideo(
    choice: MediaChoice,
    resolveYoutube: boolean,
  ) {
    if (playingMedia.some((media) => media.id === choice.id)) return;
    const owner = user?.id;
    const failure = `native-playback:${choice.id}`;
    dismissToastByKey(failure);
    try {
      await launchVideo(choice, resolveYoutube, (waiting) =>
        waiting
          ? showToast({
              key: 'native-tools',
              title: 'Installing MPV',
              message: `${choice.title} plays once MPV is ready.`,
              durationMs: null,
              busy: true,
            })
          : dismissToastByKey('native-tools'),
      );
    } catch (e) {
      if (user?.id !== owner) return;
      showToast({
        key: failure,
        tone: 'error',
        title: `Could not play ${choice.title}`,
        message: e instanceof Error ? e.message : String(e),
        actionLabel: 'Retry',
        onAction: () => void launchDesktopVideo(choice, resolveYoutube),
        durationMs: null,
      });
    }
  }
  // `allowedRoute` leaves a disabled provider's pages; its media stops too.
  $effect(() => {
    void $providers;
    if (playing && !providerEnabled(playing.id)) playing = null;
    if (music && !providerEnabled(music.id)) music = null;
  });
  $effect(() => {
    void $providers;
    if (!desktop || !user) return;
    for (const view of untrack(() => [...nativeRuns.values()]))
      if (!providerEnabled(view.media_id))
        void invoke('mpv_command', {
          command: 'stop',
          value: null,
          run: view.run,
        }).catch((e) => (error = String(e)));
  });
  onMount(() => {
    document.body.classList.toggle('desktop-app', desktop);
    const updateConnection = connectDesktopUpdates();
    const toolsConnection = desktop
      ? connectTools()
      : Promise.resolve(() => {});
    const playbackConnection = desktop
      ? connectNativePlayback((view) =>
          showToast({
            key: `native-playback:${view.media_id}`,
            tone: 'error',
            title: `${view.title} stopped`,
            message: view.error ?? 'MPV stopped playing this media.',
            durationMs: null,
          }),
        )
      : Promise.resolve(() => {});
    const incompatible = (event: Event) => {
      updateRequired = (event as CustomEvent<string>).detail;
      events?.close();
    };
    const locationChanged = () => {
      if (location.hash.startsWith('#recovery=')) {
        teardownSession();
        recoveryToken = location.hash.slice(10);
        return;
      }
      if (!user) return;
      const next = allowedRoute(
        readRoute(new URL(location.href), route),
        user,
        desktop,
        $providers,
      );
      mobileNavOpen = false;
      if (routeHref(next) !== routeHref(pendingRoute ?? route))
        showRoute(next, history.state?.scroll ?? 0, true);
    };
    const sessionExpired = () => teardownSession();
    const cancelledEdits = () => {
      unsavedChanges = true;
    };
    window.addEventListener('popstate', locationChanged);
    window.addEventListener('hashchange', locationChanged);
    window.addEventListener('thelxinoe-session-expired', sessionExpired);
    window.addEventListener('thelxinoe-unsaved-changes', cancelledEdits);
    const settingsRequested = (event: Event) => {
      if (
        (event as CustomEvent<string>).detail === 'server' &&
        user?.role === 'admin'
      ) {
        openSettings('server');
      }
    };
    window.addEventListener('thelxinoe-open-settings', settingsRequested);
    window.addEventListener('thelxinoe-update-required', incompatible);
    void boot().then(async () => {
      if (!desktop) return;
      if (user) await preloadPage(route).catch(() => {});
      await tick();
      await document.fonts.ready;
      await Promise.all(
        Array.from(
          document.querySelectorAll<HTMLImageElement>('img[src="/icon.svg"]'),
          (image) => image.decode().catch(() => {}),
        ),
      );
      try {
        await invoke('finish_startup');
      } catch (e) {
        error = String(e);
      }
    });
    return () => {
      void toolsConnection.then((disconnect) => disconnect());
      void playbackConnection.then((disconnect) => disconnect());
      void updateConnection.then((disconnect) => disconnect());
      window.removeEventListener('thelxinoe-update-required', incompatible);
      window.removeEventListener('thelxinoe-open-settings', settingsRequested);
      window.removeEventListener('popstate', locationChanged);
      window.removeEventListener('hashchange', locationChanged);
      window.removeEventListener('thelxinoe-session-expired', sessionExpired);
      window.removeEventListener('thelxinoe-unsaved-changes', cancelledEdits);
      teardownSession();
      sidebarMotion.destroy();
    };
  });
</script>

<svelte:document
  onclick={(event) => {
    playYoutubeLink(event);
    openExternalLink(event);
  }}
/>

{#if desktop}<WindowTitlebar />{/if}
<AuthVerification />
<WebUpdateReload playing={Boolean(playing)} admin={user?.role === 'admin'} />
<!-- One viewport, so a result still shows after leaving the page that started it. -->
{#if user}<ToastViewport />{/if}
{#if user && navigationReady}<SharedVideo
    available={$providers.youtube}
    openWatchlist={(watchlist) =>
      go({ ...sectionRoute('YouTube', settingsSection), watchlist })}
  />{/if}
{#if loading}
  <AuthLayout card={false}>
    <img
      class="block size-10.5 object-contain"
      src="/icon.svg"
      alt="Thelxinoe"
      width="42"
      height="42"
    />
    <p>Connecting to your library…</p>
  </AuthLayout>
{:else if offline}
  <div class="flex h-dvh flex-col overflow-hidden">
    <header
      class="flex shrink-0 items-center gap-2.5 border-b border-line bg-background/88 px-4 py-2.5"
    >
      <h1
        class="m-0 mr-auto flex min-w-0 items-center gap-2.5 text-[17px] leading-6"
      >
        <SectionIcon section="On this device" /><span class="truncate"
          >On this device</span
        >
      </h1>
      <span
        class="inline-flex items-center gap-1.75 text-[10px] whitespace-nowrap text-muted"
        ><i class="size-1.25 rounded-full bg-warning"></i>Server unreachable</span
      >
    </header>
    <div class="min-h-0 flex-1 overflow-y-auto p-6 compact:p-3">
      {#if playing}<div
          class="-mx-6 -mt-6 mb-6 compact:-mx-3 compact:-mt-3 compact:mb-3"
        >
          {#await players.video()}<p role="status">
              Loading player…
            </p>{:then { default: Player }}<Player
              choice={playing}
              closed={() => (playing = null)}
            />{:catch error}<Notice role="alert" variant="error"
              >{String(error)}</Notice
            >{/await}
        </div>{/if}
      {#await pages.device() then { default: DevicePage }}<DevicePage
          play={(choice) => (playing = choice)}
        />{:catch error}<Notice role="alert" variant="error"
          >{String(error)}</Notice
        >{/await}
    </div>
  </div>
{:else if updateRequired}
  <AuthLayout>
    <h1>Update required</h1>
    <p>{updateRequired}</p>
    {#if desktop}<div class={statsClass}><DesktopVersion /></div>
      <FormField
        >Server address<input
          class={formControlClass}
          bind:value={serverAddress}
        /></FormField
      ><Button
        size="form"
        variant="secondary"
        type="submit"
        onclick={() =>
          act(async () => {
            await changeServer(serverAddress);
            await boot();
          })}>Connect to server</Button
      >{:else}<Button
        size="form"
        variant="secondary"
        type="submit"
        onclick={() => location.reload()}>Reload current web app</Button
      >{/if}
  </AuthLayout>
{:else if recoveryToken}
  <AuthLayout
    ><Recovery
      token={recoveryToken}
      completed={() => {
        recoveryToken = '';
        void boot();
      }}
    /></AuthLayout
  >
{:else if !user}
  <AuthLayout
    ><SignIn
      {setup}
      bind:serverAddress
      options={authOptions}
      prepare={prepareSignIn}
      authenticated={signedIn}
      initialError={signInError || error}
    />
    <!-- Updating the desktop must not depend on reaching or signing in to a server. -->
    {#if desktop}<div
        class="mt-6 flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-t border-line pt-4 text-xs text-muted"
      >
        Desktop version<DesktopVersion inline />
      </div>{/if}</AuthLayout
  >
{:else if !desktop && desktopRequest}
  <AuthLayout
    ><DesktopApproval
      request={desktopRequest}
      {user}
      completed={() => {
        desktopRequest = '';
        history.replaceState(null, '', location.pathname);
      }}
    /></AuthLayout
  >
{:else}
  <div
    class="app-shell flex h-dvh overflow-hidden desktop-shell:mt-8 desktop-shell:h-[calc(100dvh-32px)]"
    bind:this={shell}
    data-sidebar-shell
    use:sidebarMotion.connect
  >
    {#snippet navigation(currentUser: User)}
      <Sidebar
        {section}
        {settingsSection}
        {collapsed}
        user={currentUser}
        navigate={(name) => void navigate(name)}
        toggle={() => void toggleSidebar()}
        logout={() => void logout()}
        onClose={compact ? () => (mobileNavOpen = false) : undefined}
      />
    {/snippet}
    {#if compact}
      <Drawer
        modal
        open={mobileNavOpen}
        id="mobile-navigation"
        aria-label="Navigation menu"
        class="inset-0 h-dvh w-64 max-w-[calc(100vw-3rem)] backdrop:bg-black/53 desktop-shell:h-[calc(100dvh-32px)]"
        onClose={() => (mobileNavOpen = false)}
      >
        {@render navigation(user)}
      </Drawer>
    {:else}
      {@render navigation(user)}
    {/if}
    <main
      class="content flex min-w-0 flex-1 flex-col overflow-hidden compact:pt-(--mobile-player-height)"
      bind:this={main}
      style:--mobile-player-height={`${compact ? pinnedPlayerHeight : 0}px`}
      style:--docks-height={`${(music ? dockHeight : 0) + (deviceCopies.docked ? downloadsHeight : 0)}px`}
    >
      <header
        class="page-header hidden shrink-0 items-center gap-2.5 border-b border-line bg-background/88 px-3 py-1.5 compact:flex"
      >
        {#if compact}
          <Button
            variant="ghost"
            size="icon"
            class="size-11 shrink-0"
            aria-label="Open navigation"
            aria-haspopup="dialog"
            aria-controls="mobile-navigation"
            aria-expanded={mobileNavOpen}
            onclick={() => (mobileNavOpen = true)}
            ><Menu class="size-5" /></Button
          >
        {/if}
        <div class="mr-auto min-w-0">
          <h1
            class="m-0 flex min-w-0 items-center gap-2.5 text-[17px] leading-6"
          >
            <SectionIcon {section} /><span class="truncate">{section}</span>
          </h1>
        </div>
        <span
          class="connection inline-flex items-center gap-1.75 text-[10px] whitespace-nowrap text-muted compact:text-[0px]"
          ><i
            class={[
              'size-1.25 rounded-full',
              connected ? 'bg-success' : 'bg-warning',
            ]}
            class:online={connected}
          ></i>{connected ? 'Connected' : 'Reconnecting'}</span
        >
      </header>
      <div
        class={[
          'workspace-scroll relative min-h-0 min-w-0 flex-1 overflow-x-hidden overflow-y-auto [overflow-anchor:none]',
          providerPage
            ? 'pt-3 pr-0 pb-0 pl-3'
            : section === 'Settings' || section === 'Music'
              ? 'p-0'
              : 'p-6 narrow:p-4 compact:p-3',
        ]}
        bind:this={workspace}
        bind:clientHeight={workspaceHeight}
        style:--workspace-height={`${workspaceHeight}px`}
        class:provider-workspace={providerPage}
        class:settings-workspace={section === 'Settings'}
        data-feed-scroll
        data-sidebar-resize="x"
        data-sidebar-resize-origin
        use:sidebarLayout
        use:mediaMotion.connect
        use:zoomWheel
      >
        {#if $appearanceError}<p class="text-muted" role="status">
            {$appearanceError}
          </p>{/if}
        {#if error}<Notice variant="error" role="alert">{error}</Notice>{/if}
        {#if unsavedChanges}<Notice role="status"
            >Unsaved changes were cancelled when leaving the form.</Notice
          >{/if}
        {#if playing}<div
            use:pinnedPlayer
            transition:playerFrameReveal
            class={[
              'player-frame compact:fixed compact:inset-x-0 compact:top-0 compact:z-70 compact:m-0',
              providerPage
                ? '-mt-3 -ml-3'
                : section === 'Settings' || section === 'Music'
                  ? ''
                  : '-mx-6 -mt-6 narrow:-mx-4 narrow:-mt-4',
            ]}
          >
            {#await players.video()}<p role="status">
                Loading player…
              </p>{:then { default: Player }}<Player
                choice={playing}
                closed={() => (playing = null)}
                advance={(next) => (playing = next)}
                resizable
              />{:catch error}<Notice role="alert" variant="error"
                >{String(error)}</Notice
              >{/await}
          </div>{/if}
        <div
          class="min-w-0"
          class:h-full={section === 'YouTube' || section === 'Music'}
          data-page-content
          use:pageTransition.connect
        >
          <FeatureOutlet
            {route}
            {user}
            playing={playingMedia}
            play={playMedia}
            navigate={(name) => void navigate(name)}
            {openSettings}
            go={(destination, replace) => {
              if (pageIsCurrent()) go(destination, replace);
            }}
            updateFilters={(destination, replace) => {
              if (pageIsCurrent()) updateFilters(destination, replace);
            }}
            sessionEnded={sessionRevoked}
            {switchServer}
            profileChanged={(id, avatar) => {
              if (user?.id === id) user = { ...user, avatar };
            }}
          />
        </div>
        {#if pageLoading && workspace}<PageLoading
            surface={pageLoading}
            viewport={workspace}
          />{/if}
      </div>
      {#if music}<div
          class="grid shrink-0 grid-cols-[minmax(0,1fr)] grid-rows-[1fr] items-start"
          bind:clientHeight={dockHeight}
          transition:dockReveal
          onoutrostart={() => musicPlayer.stop?.()}
        >
          {#await players.music() then { default: MusicDock }}<MusicDock
              choice={music}
              closed={() => (music = null)}
            />{:catch error}<Notice role="alert" variant="error"
              >{String(error)}</Notice
            >{/await}
        </div>{/if}
      {#if deviceCopies.docked}<div
          class="grid shrink-0 grid-cols-[minmax(0,1fr)] grid-rows-[1fr] items-start"
          bind:clientHeight={downloadsHeight}
          transition:dockReveal
        >
          <DownloadDock play={playMedia} />
        </div>{/if}
    </main>
  </div>
{/if}

<SelectMenu />
