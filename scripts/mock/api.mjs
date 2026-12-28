import {
  admin,
  art,
  discoverSeed,
  iso,
  librarySeed,
  member,
  musicSeed,
  now,
  videoSeed,
  viewer,
} from './data.mjs';
import { mediaApi, onlineApi } from './media.mjs';
import { titleDiscover, titleSeed, titlesApi } from './titles.mjs';
import { servicesApi, settingsApi, settingsSeed } from './settings.mjs';
import { playbackApi } from './playback.mjs';
import { deviceCopiesApi } from './device-copies.mjs';
import { scenarioSeed, serviceAttention } from './scenarios.mjs';
import { waitForServerAction } from './timing.mjs';
import { apiVersion } from '../../frontend/api-version.mjs';

export function createMockState() {
  const library = librarySeed();
  const titles = titleSeed();
  const discover = discoverSeed(titleDiscover(titles));
  const videos = videoSeed();
  const music = musicSeed(library);
  const artistNamed = (name) =>
    music.artists.find((artist) => artist.name === name);
  // The artist's nth album still to request.
  const wanted = (artist, n) =>
    music.albums.filter(
      (album) =>
        album.artist_id === artist.id && album.requestable && !album.in_library,
    )[n];
  const harbor = artistNamed('Harbor Lights');
  const musicRequests = [
    [wanted(music.artists[0], 0), 'requested', admin],
    [harbor, 'pending', member, 'artist'],
    [wanted(harbor, 1), 'pending', member],
    [wanted(harbor, 2), 'pending', member],
    [wanted(artistNamed('Low Tide'), 0), 'failed', member],
  ].map(([item, state, user, target = 'item'], i) => ({
    id: `music-request-${i + 1}`,
    external_id: target === 'artist' ? item.id : item.external_id,
    title: target === 'artist' ? item.name : item.title,
    target,
    artist: target === 'artist' ? item.name : item.artist,
    artist_id: target === 'artist' ? item.id : item.artist_id,
    state,
    created_at: now() - (i + 1) * 3600,
    error:
      state === 'failed'
        ? 'Lidarr found no release matching the quality profile'
        : null,
    username: user.username,
    user_id: user.id,
    service: 'Lidarr',
    kind: 'lidarr',
    attention: null,
  }));
  const requests = discover
    .filter((m) => [2, 3].includes(m.mediaInfo.status))
    .slice(0, 8)
    .map((media, i) => ({
      id: i + 1,
      status: media.mediaInfo.status === 2 ? 1 : 2,
      createdAt: iso(-i * 86400),
      type: media.mediaType,
      requestedBy: {
        id: i % 2 ? 2 : 1,
        username: i % 2 ? member.username : admin.username,
      },
      seasons: media.mediaType === 'tv' ? [{ seasonNumber: 1, status: 2 }] : [],
      media: {
        tmdbId: media.id,
        mediaType: media.mediaType,
        status: media.mediaInfo.status,
      },
    }));
  for (const media of discover)
    media.mediaInfo.requests = requests.filter(
      (r) => r.type === media.mediaType && r.media.tmdbId === media.id,
    );
  const streams = (kind) =>
    Array.from({ length: 16 }, (_, i) => ({
      ...(kind === 'twitch'
        ? { id: `twitch-${i}`, login: `channel${i}` }
        : { slug: `creator${i}`, live: i < 13 }),
      display_name: kind === 'twitch' ? `Channel ${i + 1}` : `Creator ${i + 1}`,
      title: [
        'Exploring the northern wilderness',
        'Live from the studio',
        'Building an observatory from scratch: pouring the foundation, wiring the dome and answering every question from chat until the sun comes up',
        'Evening games',
      ][i % 4],
      category: ['Science & Technology', 'Music', 'Just Chatting', 'Gaming'][
        i % 4
      ],
      viewers: 750 + i * 137,
      thumbnail_url: art('video', i),
      profile_image_url: art('person', i),
      started_at: iso(-3600),
      fetched_at: now(),
      updated_at: now(),
      error: null,
      language: 'en',
      mature: false,
      tags: ['English', 'Community'],
    }));
  return {
    ...settingsSeed(),
    scenarios: scenarioSeed(),
    titles,
    signedIn: true,
    viewer: 'admin',
    sequence: 100,
    library,
    discover,
    requests,
    music,
    musicRequests,
    videos,
    videoTemplate: structuredClone(videos[5]),
    users: [
      { ...admin },
      { ...member },
      { id: 'user-robin', username: 'Robin', role: 'user', timezone: 'UTC' },
    ],
    mediaStates: Object.fromEntries(
      ['movie-4', 'movie-5', 'show-1', 'artist-0'].map((id) => [
        id,
        { favorite: true, watch_later: id.startsWith('movie'), watched: false },
      ]),
    ),
    playlists: [
      {
        id: 'playlist-1',
        name: 'Evening listening',
        description: 'Studio sessions and quiet tracks',
        owner_id: admin.id,
        owner: admin.username,
        favorite: true,
        revision: 1,
        access: 'read',
        sort_mode: 'manual',
        sort_direction: 'asc',
        items: library.filter((item) => item.kind === 'track').slice(0, 12),
      },
      {
        id: 'playlist-2',
        name: 'On the road',
        description: '',
        owner_id: admin.id,
        owner: admin.username,
        favorite: false,
        revision: 1,
        access: 'private',
        sort_mode: 'manual',
        sort_direction: 'asc',
        items: library.filter((item) => item.kind === 'track').slice(12, 22),
      },
      {
        id: 'playlist-3',
        name: 'Shared mix',
        description: '',
        owner_id: 'user-robin',
        owner: 'Robin',
        favorite: false,
        revision: 1,
        access: 'add',
        sort_mode: 'manual',
        sort_direction: 'asc',
        items: library.filter((item) => item.kind === 'track').slice(4, 9),
      },
    ],
    watchlists: [
      {
        id: 1,
        name: 'Watch Later',
        isDefault: true,
        autoDownload: false,
        autoRemoveWatched: false,
        sortMode: 'manual',
        sortDirection: 'asc',
        createdAt: iso(-7 * 86400),
        updatedAt: iso(),
        items: videos.slice(4, 10).map((video, manualPosition) => ({
          videoId: video.videoId,
          video,
          manualPosition,
          addedAt: iso(-manualPosition * 3600),
        })),
      },
      {
        id: 2,
        name: 'Weekend videos',
        isDefault: false,
        autoDownload: false,
        autoRemoveWatched: false,
        sortMode: 'manual',
        sortDirection: 'asc',
        createdAt: iso(-3 * 86400),
        updatedAt: iso(),
        items: videos.slice(10, 14).map((video, manualPosition) => ({
          videoId: video.videoId,
          video,
          manualPosition,
          addedAt: iso(),
        })),
      },
    ],
    connected: { youtube: true, twitch: true, kick: true },
    twitch: streams('twitch'),
    kick: streams('kick'),
    approvals: {},
    playback: {},
    // Playback a device copy reported after the fact.
    deviceCopiesPlayed: [],
    // Bytes per second copy files are sent at; null sends them at once.
    deviceCopyRate: null,
    segmentsByMedia: {},
    operations: {},
    preferences: { timezone_override: null, time_format_override: null },
    appearance: {
      provider_preferences: {},
      audio_volume: 1,
      player_height: null,
      youtube_card_shortcuts: [],
      theme: 'light',
      sidebar_collapsed: false,
      poster_columns: 9,
      video_columns: 6,
      animation_duration_ms: 200,
      fade_watched: true,
      thumbnail_fit: 'contain',
    },
  };
}

export async function installMockApi(page, currentState, events) {
  await page.route('**/api/v1/**', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname.slice('/api/v1'.length);
    const s = currentState();
    const c = {
      path,
      method: request.method(),
      body: request.postDataJSON() ?? {},
      query: url.searchParams,
      origin: url.origin,
      // Work a request leaves running, such as a scan, reports only while its
      // state is current, so it never reaches a test after a reset.
      emit: (kind, payload) => {
        if (currentState() === s) events.emit(kind, payload);
      },
      async json(value) {
        const write =
          !['GET', 'HEAD'].includes(request.method()) &&
          ![
            '/auth/event-ticket',
            '/online/youtube/browse',
            '/admin/recyclarr/configuration/validate',
            '/auth/login',
          ].includes(path);
        if (write) {
          const change =
            path === '/me/preferences'
              ? 'preferences.changed'
              : path === '/admin/settings'
                ? 'server.settings.changed'
                : path === '/me/avatar'
                  ? 'account.profile.changed'
                  : path.startsWith('/playlists')
                    ? 'playlists.changed'
                    : /^\/catalog\/[^/]+\/(state|watched)$/.test(path)
                      ? 'media-state.changed'
                      : /^\/catalog\/roots\/[^/]+\/scan$/.test(path)
                        ? null
                        : path.startsWith('/catalog') ||
                            path.startsWith('/admin/media')
                          ? 'catalog.changed'
                          : path.startsWith('/admin/jobs')
                            ? 'jobs.changed'
                            : path.startsWith('/admin/product-update')
                              ? 'product.changed'
                              : path.startsWith('/admin/online')
                                ? 'online.configuration.changed'
                                : path.startsWith('/online/youtube/')
                                  ? 'youtube.changed'
                                  : path.startsWith('/online/')
                                    ? 'online.account.changed'
                                    : null;
          if (path === '/me/preferences') viewer(s).timezone = value.timezone;
          if (change)
            events.emit(
              change,
              change === 'preferences.changed'
                ? value
                : change === 'playlists.changed'
                  ? { id: path.split('/')[2] ?? value.id }
                  : {},
            );
          if (
            !['/me/appearance', '/playback'].includes(path) &&
            !path.startsWith('/playback/')
          )
            s.audit.unshift({
              id: `audit-${++s.sequence}`,
              action: path.startsWith('/admin/')
                ? `${path.split('/')[2]}.update`
                : `${path.split('/')[1]}.update`,
              target: path,
              actor: viewer(s).username,
              actor_id: viewer(s).id,
              created_at: now(),
            });
        }
        await route.fulfill({ json: value });
        return true;
      },
      async image(body) {
        await route.fulfill({ contentType: 'image/svg+xml', body });
        return true;
      },
      async fail(status, message) {
        await route.fulfill({
          status,
          json: { error: { message } },
          headers: { 'x-thelxinoe-mock-error': 'handled' },
        });
        return true;
      },
    };
    await waitForServerAction(s, c);
    if (path === '/health') return c.json({ api_version: apiVersion() });
    if (path === '/setup') return c.json({ setup_required: false });
    if (path === '/timezones')
      return c.json({
        timezones: [
          'UTC',
          'Europe/Paris',
          'Europe/London',
          'America/New_York',
          'America/Los_Angeles',
          'Asia/Tokyo',
          'Australia/Sydney',
        ],
      });
    if (path === '/auth/event-ticket')
      return c.json({
        ticket: 'preview',
        epoch: 'preview',
        cursor: events.cursor(),
        version: 1,
      });
    if (path === '/auth/me')
      return s.signedIn
        ? c.json({ user: viewer(s) })
        : c.fail(401, 'Sign in required');
    if (path === '/auth/login') {
      s.signedIn = true;
      return c.json({ user: viewer(s) });
    }
    if (path === '/auth/logout') {
      s.signedIn = false;
      return c.json({ signed_out: true });
    }
    if (path === '/auth/methods')
      return c.json({
        canonical_url: url.origin,
        passkeys: true,
        oidc: s.oidc.provider
          ? { label: s.oidc.provider.label, available: true }
          : null,
        server_id: 'disposable-preview',
      });
    if (path === '/auth/passkey/finish') {
      s.signedIn = true;
      return c.json({ user: viewer(s), verified: true });
    }
    if (path === '/auth/oidc/start')
      return c.json({ url: `${url.origin}/__mock/auth` });
    if (
      viewer(s).role !== 'admin' &&
      (path.startsWith('/admin/') || /^\/users(\/|$)/.test(path))
    )
      return c.fail(403, 'This action requires additional permissions');
    if (path === '/me/attention')
      return c.json(
        viewer(s).role === 'admin'
          ? serviceAttention(s)
          : { items: [], activity: [] },
      );
    for (const handler of [
      settingsApi,
      servicesApi,
      playbackApi,
      deviceCopiesApi,
      titlesApi,
      mediaApi,
      onlineApi,
    ])
      if (await handler(s, c)) return;
    return route.fallback();
  });
  // Like the server, announce each change to the services view.
  let seen;
  async function watch() {
    let observed;
    await servicesApi(currentState(), {
      path: '/admin/services',
      method: 'GET',
      body: {},
      query: new URLSearchParams(),
      emit() {},
      json: (value) => (observed = value),
      fail: (status, message) => (observed = { status, message }),
    });
    const digest = JSON.stringify(observed);
    if (seen !== undefined && digest !== seen) events.emit('stack.changed', {});
    seen = digest;
  }
  setInterval(() => void watch().catch(console.error), 1000);
}
