import {
  admin,
  art,
  iso,
  now,
  protection,
  statistics,
  viewer,
} from './data.mjs';
import { airings, inLibrary, statusOf, virtualCards } from './titles.mjs';
import { artwork } from '../density-fixtures.mjs';

// Downloads report their progress over a few seconds, like the server's worker.
function simulateDownload(video, emit) {
  const totalBytes = 540 * 1024 ** 2;
  const download = {
    videoId: video.videoId,
    status: 'downloading',
    fileSizeBytes: 0,
    pinned: false,
    downloadedBytes: 0,
    totalBytes,
    mediaKind: 'video',
    requestedAt: iso(),
  };
  video.download = download;
  const report = () =>
    emit('online.download.progress', {
      video_id: video.videoId,
      state: download.status,
      size: download.fileSizeBytes,
      downloaded_bytes: download.downloadedBytes,
      total_bytes: totalBytes,
      media_kind: download.mediaKind,
      width: download.widthPixels,
      height: download.heightPixels,
      frame_rate: download.frameRate,
    });
  const timer = setInterval(() => {
    if (video.download !== download) return clearInterval(timer);
    download.downloadedBytes += totalBytes / 16;
    if (download.downloadedBytes >= totalBytes) {
      clearInterval(timer);
      Object.assign(download, {
        status: 'ready',
        fileSizeBytes: totalBytes,
        widthPixels: 1920,
        heightPixels: 1080,
        frameRate: 30,
      });
    }
    report();
    if (download.status === 'ready')
      emit('online.download.changed', { video_id: video.videoId });
  }, 500);
  timer.unref();
}

export async function mediaApi(s, c) {
  const { path, method, body, query, json, fail } = c;
  // Watching a title clears it from Watch Later, and finishing every episode
  // clears its season and show.
  const clearWatchLater = (item) => {
    const watched = (id) => Boolean(s.mediaStates[id]?.watched);
    const done = (parent) =>
      s.library
        .filter(
          (child) =>
            child.kind === 'episode' &&
            (child.parent_id === parent ||
              s.library.find((season) => season.id === child.parent_id)
                ?.parent_id === parent),
        )
        .every((child) => watched(child.id));
    const clear = (id) => {
      if (s.mediaStates[id]) s.mediaStates[id].watch_later = false;
    };
    clear(item.id);
    if (item.kind !== 'episode') return;
    const season = s.library.find((entry) => entry.id === item.parent_id);
    if (season && done(season.id)) clear(season.id);
    if (season?.parent_id && done(season.parent_id)) clear(season.parent_id);
  };
  const parents = new Map(s.library.map((item) => [item.id, item.parent_id]));
  // Radarr and Sonarr fanart: seasons and episodes use their show's. Every
  // third title has none, as unmatched files don't.
  const backdrop = (entry) => {
    const owner =
      entry.kind === 'season'
        ? parents.get(entry.id)
        : entry.kind === 'episode'
          ? parents.get(parents.get(entry.id))
          : ['movie', 'show'].includes(entry.kind)
            ? entry.id
            : null;
    const index = Number(owner?.split('-')[1]);
    const title = s.library.find((entry) => entry.id === owner);
    // Unmatched movies have no Radarr fanart.
    if (title?.kind === 'movie' && !title.metadata?.tmdb_id) return null;
    return owner && index % 3 !== 2 ? art('video', index + 3) : null;
  };
  const card = (item) => {
    const watched = (entry) => {
      if (!['show', 'season'].includes(entry.kind))
        return Boolean(s.mediaStates[entry.id]?.watched);
      const episodes = s.library.filter(
        (child) =>
          child.kind === 'episode' &&
          (child.parent_id === entry.id ||
            parents.get(child.parent_id) === entry.id),
      );
      return episodes.length > 0 && episodes.every(watched);
    };
    return {
      ...item,
      watched: watched(item),
      status: statusOf(s, item),
      backdrop_url: backdrop(item),
      ...(item.kind === 'show'
        ? { ended: item.metadata.status === 'ended' }
        : {}),
    };
  };
  // One page of a list, as the server cuts it.
  const offset = Number(query.get('offset') ?? 0);
  const page = (list) =>
    list.slice(offset, offset + Number(query.get('limit') ?? 500));
  // Top-level movies and shows, filtered and sorted before the page is cut.
  const titleList = (kind) => {
    const started = (item) =>
      item.kind === 'movie'
        ? item.position > 0
        : s.library.some(
            (episode) =>
              episode.kind === 'episode' &&
              parents.get(episode.parent_id) === item.id &&
              (episode.position > 0 || s.mediaStates[episode.id]?.watched),
          );
    // What the server reads from library files, Radarr and Sonarr.
    const sortValues = (item) => {
      const index = Number(item.id.split('-')[1]);
      const size = Math.round((2 + ((index * 5) % 23) * 0.5) * 1024 ** 3);
      if (item.kind === 'movie')
        return {
          size: item.available === false ? undefined : size,
          runtime: 85 + ((index * 11) % 60),
          released:
            Date.UTC(item.year, (index * 5) % 12, 1 + (index % 28), 12) / 1000,
        };
      const episodes = s.library.filter(
        (episode) =>
          episode.kind === 'episode' &&
          parents.get(episode.parent_id) === item.id &&
          episode.available !== false,
      ).length;
      return {
        size: episodes ? size : undefined,
        episodes: episodes || undefined,
        ...airings(s, item.id),
      };
    };
    // Radarr and Sonarr titles have no library item, so no date added.
    const entry = (item, index, own) => {
      const availability = [
        ...(item.available ? ['downloaded'] : []),
        ...(['downloading', 'queued'].includes(item.status?.state)
          ? ['downloading']
          : []),
        ...(item.status?.state === 'upcoming' ? ['upcoming'] : []),
      ];
      const values = {
        added: own ? now() - index * 86400 : undefined,
        rating: item.metadata?.rating,
        ...(own ? sortValues(own) : {}),
      };
      return {
        card: {
          ...item,
          ...Object.fromEntries(
            Object.entries(values).filter(([, value]) => value !== undefined),
          ),
        },
        title: item.title.toLowerCase(),
        genres: item.metadata?.genres ?? [],
        watch: item.watched
          ? 'watched'
          : own && started(own)
            ? 'in_progress'
            : 'unwatched',
        availability: availability.length ? availability : ['not_downloaded'],
      };
    };
    // A movie without files that Radarr no longer lists leaves the library.
    const own = s.library.filter(
      (item) =>
        item.kind === kind &&
        (kind !== 'movie' || item.available !== false || statusOf(s, item)),
    );
    const genres = [...new Set(own.flatMap((item) => item.metadata.genres))];
    let shelf = own
      .filter((_, index) =>
        query.get('collection')
          ? index % 3 === Number(query.get('collection').slice(-1))
          : true,
      )
      .map((item, index) => entry(card(item), index, item));
    if (!query.get('collection'))
      shelf.push(...virtualCards(s, kind).map((item) => entry(item, 0, null)));
    const q = query.get('q')?.toLowerCase();
    if (q) shelf = shelf.filter((item) => item.title.includes(q));
    const tally = (names, of) =>
      Object.fromEntries(
        names.map((name) => [name, shelf.filter((e) => of(e, name)).length]),
      );
    const counts = {
      watch: tally(
        ['unwatched', 'in_progress', 'watched'],
        (e, name) => e.watch === name,
      ),
      availability: tally(
        ['downloaded', 'downloading', 'upcoming', 'not_downloaded'],
        (e, name) => e.availability.includes(name),
      ),
      ...(kind === 'show'
        ? {
            series: tally(
              ['continuing', 'ended'],
              (e, name) => Boolean(e.card.ended) === (name === 'ended'),
            ),
          }
        : {}),
    };
    const chosen = (name) => query.get(name)?.split(',');
    shelf = shelf.filter(
      (e) =>
        (!chosen('watch') || chosen('watch').includes(e.watch)) &&
        (!chosen('availability') ||
          e.availability.some((a) => chosen('availability').includes(a))) &&
        (kind !== 'show' ||
          !query.get('series') ||
          Boolean(e.card.ended) === (query.get('series') === 'ended')) &&
        (!query.get('genre') || e.genres.includes(query.get('genre'))),
    );
    const sort = query.get('sort') ?? 'title';
    const desc = query.get('order') === 'desc';
    const value = (e) => e.card[sort];
    shelf.sort((a, b) => {
      const title = a.title.localeCompare(b.title);
      if (sort === 'title') return desc ? -title : title;
      const [x, y] = [value(a), value(b)];
      // Titles without the value come last either way.
      if ((x == null) !== (y == null)) return x == null ? 1 : -1;
      return (x == null ? 0 : desc ? y - x : x - y) || title;
    });
    return {
      items: page(shelf).map((e) => e.card),
      total: shelf.length,
      counts,
      genres,
    };
  };
  if (
    path === '/catalog' &&
    !query.has('parent') &&
    ['movie', 'show'].includes(query.get('kind'))
  )
    return json(titleList(query.get('kind')));
  if (path === '/catalog') {
    const kind = query.get('kind');
    const parent = query.get('parent');
    const ancestor = query.get('ancestor');
    const byId = new Map(s.library.map((item) => [item.id, item]));
    const under = (item) =>
      item.parent_id === ancestor ||
      byId.get(item.parent_id)?.parent_id === ancestor;
    let items = s.library.filter((item) =>
      parent || ancestor
        ? (!parent || item.parent_id === parent) &&
          (!ancestor || under(item)) &&
          (!kind || item.kind === kind)
        : item.kind === (kind ?? 'movie'),
    );
    if (query.get('q'))
      items = items.filter((item) =>
        item.title.toLowerCase().includes(query.get('q').toLowerCase()),
      );
    const sort = query.get('sort');
    const desc = query.get('order') === 'desc';
    const byTitle = (a, b) => a.title.localeCompare(b.title);
    if (sort) {
      const value = (item) =>
        sort === 'year'
          ? (item.year ?? null)
          : sort === 'added'
            ? s.library.indexOf(item)
            : null;
      items = [...items].sort((a, b) => {
        if (sort === 'title') return desc ? -byTitle(a, b) : byTitle(a, b);
        const [x, y] = [value(a), value(b)];
        if ((x == null) !== (y == null)) return x == null ? 1 : -1;
        return (x == null ? 0 : desc ? y - x : x - y) || byTitle(a, b);
      });
    } else if (ancestor)
      // An artist's tracks come album by album.
      items = [...items].sort(
        (a, b) =>
          byTitle(byId.get(a.parent_id) ?? a, byId.get(b.parent_id) ?? b) ||
          (a.sort_number ?? 0) - (b.sort_number ?? 0) ||
          byTitle(a, b),
      );
    // What the music pages show beside each item, as the server computes it.
    const children = (id) =>
      s.library.filter((entry) => entry.parent_id === id);
    const facts = (item) => {
      const parentItem = byId.get(item.parent_id);
      const grandParent = byId.get(parentItem?.parent_id);
      if (item.kind === 'track')
        return {
          ...item,
          audio: { codec: 'flac', sample_rate: 44100, bit_depth: 16 },
          album: parentItem?.title ?? null,
          artist: grandParent?.title ?? null,
          artist_id: grandParent?.id ?? null,
        };
      if (!['album', 'artist'].includes(item.kind)) return item;
      const tracks =
        item.kind === 'album'
          ? children(item.id)
          : children(item.id).flatMap((album) => children(album.id));
      return {
        ...item,
        track_count: tracks.length,
        duration: tracks.reduce((sum, track) => sum + (track.duration ?? 0), 0),
        ...(item.kind === 'album'
          ? { artist: parentItem?.title ?? null }
          : { album_count: children(item.id).length }),
      };
    };
    return json({
      items: page(items).map((item) => facts(card(item))),
      total: items.length,
    });
  }
  if (path === '/catalog/collections')
    return json({
      items: ['Horizon Collection', 'Night Stories', 'Journeys'].map(
        (name, i) => ({ id: `collection-${i}`, name, count: 8 }),
      ),
    });
  s.roots ??= ['movies', 'shows', 'music'].map((kind) => ({
    id: `root-${kind}`,
    name: kind,
    kind,
    path: `/media/${kind}`,
    last_scan: now() - 3600,
    scan_error: null,
  }));
  const scanSoon = (root) =>
    setTimeout(() => {
      root.last_scan = now();
      c.emit('catalog.changed', { root_id: root.id });
    }, 1500);
  if (path === '/catalog/roots' && method === 'POST') {
    const inside = (child, parent) =>
      child === parent || child.startsWith(`${parent}/`);
    if (!body.name?.trim() || !inside(body.path, '/media'))
      return fail(
        400,
        'Enter a library folder name and a folder inside /media',
      );
    if (
      s.roots.some(
        (root) => inside(body.path, root.path) || inside(root.path, body.path),
      )
    )
      return fail(409, 'Library folders cannot overlap');
    const root = {
      id: `root-${++s.sequence}`,
      name: body.name,
      kind: body.kind,
      path: body.path,
      last_scan: null,
      scan_error: null,
    };
    s.roots.push(root);
    scanSoon(root);
    return json({ id: root.id });
  }
  if (path === '/catalog/roots')
    return json({
      media_mount: '/media',
      items: [...s.roots].sort((a, b) => a.name.localeCompare(b.name)),
    });
  const folder = path.match(/^\/catalog\/roots\/([^/]+)(\/scan)?$/);
  if (folder) {
    const root = s.roots.find((root) => root.id === folder[1]);
    if (!root) return fail(404, 'Library not found');
    if (folder[2]) {
      scanSoon(root);
      return json({ job_id: 'mock-scan' });
    }
    if (method === 'PATCH') {
      root.name = body.name;
      return json({ saved: true });
    }
    if (method !== 'DELETE') return fail(405, 'Unsupported method');
    s.roots = s.roots.filter((other) => other !== root);
    // The kind's titles leave the library with its last folder.
    const kinds = {
      movies: ['movie'],
      shows: ['show', 'season', 'episode'],
      music: ['artist', 'album', 'track'],
    }[root.kind];
    if (!s.roots.some((other) => other.kind === root.kind))
      s.library = s.library.filter((item) => !kinds.includes(item.kind));
    return json({ deleted: true });
  }
  const catalog = path.match(/^\/catalog\/([^/]+)(?:\/(.*))?$/);
  if (catalog) {
    const item = s.library.find((item) => item.id === catalog[1]);
    if (!item) return fail(404, 'Media not found');
    const action = catalog[2];
    if (action === 'state') {
      s.mediaStates[item.id] ??= {
        favorite: false,
        watch_later: false,
        watched: false,
      };
      if (method === 'PUT') {
        if (
          ('watched' in body &&
            !['movie', 'episode', 'track'].includes(item.kind)) ||
          ('watch_later' in body &&
            !['movie', 'show', 'season', 'episode'].includes(item.kind))
        )
          return fail(
            400,
            'This state is not supported for this kind of media item',
          );
        Object.assign(s.mediaStates[item.id], body);
        if (body.watched) clearWatchLater(item);
      }
      return json(s.mediaStates[item.id]);
    }
    if (action === 'watched' && method === 'PUT') {
      const number = (entry) => entry.sort_number ?? 0;
      const seasonOf = (episode) =>
        s.library.find((entry) => entry.id === episode.parent_id);
      let episodes;
      if (item.kind === 'season' && !body.through)
        episodes = s.library.filter(
          (entry) => entry.kind === 'episode' && entry.parent_id === item.id,
        );
      else if (item.kind === 'episode' && body.through) {
        const season = seasonOf(item);
        // Earlier seasons and episodes; Specials only count other Specials.
        const before = (entry) => {
          const other = seasonOf(entry);
          if (other?.parent_id !== season?.parent_id) return false;
          if (!number(season))
            return !number(other) && number(entry) <= number(item);
          return (
            number(other) > 0 &&
            (number(other) < number(season) ||
              (number(other) === number(season) &&
                number(entry) <= number(item)))
          );
        };
        episodes = s.library.filter(
          (entry) => entry.kind === 'episode' && before(entry),
        );
      } else if (item.kind === 'episode') episodes = [item];
      else
        return fail(
          400,
          'Mark a season, an episode, or an episode and those before it',
        );
      for (const episode of episodes) {
        s.mediaStates[episode.id] ??= {
          favorite: false,
          watch_later: false,
          watched: false,
        };
        s.mediaStates[episode.id].watched = body.watched;
        if (body.watched) clearWatchLater(episode);
      }
      return json({ episodes: episodes.length });
    }
    if (action === 'segments') {
      s.segmentsByMedia[item.id] ??= [
        {
          id: 'intro',
          kind: 'Intro',
          start: 0,
          end: 10,
          source: 'local',
          confidence: 1,
        },
        {
          id: 'credits',
          kind: 'Credits',
          start: 80,
          end: 90,
          source: 'local',
          confidence: 1,
        },
      ];
      if (method === 'PUT')
        s.segmentsByMedia[item.id] = body.reset ? [] : body.items;
      return json({
        generation: 'preview',
        preferences: s.skipping,
        items: s.segmentsByMedia[item.id],
      });
    }
    if (action === 'segments/analyze') return json({ queued: true });
    if (action === 'next') {
      // The server's show order: regular seasons, then episodes. The played
      // file plays past every episode it holds.
      const parent = (entry) =>
        s.library.find((other) => other.id === entry.parent_id);
      const show = parent(item)?.parent_id;
      const byNumber = (a, b) => a.sort_number - b.sort_number;
      const order = s.library
        .filter(
          (season) =>
            season.kind === 'season' &&
            season.parent_id === show &&
            season.sort_number > 0,
        )
        .sort(byNumber)
        .flatMap((season) =>
          s.library
            .filter(
              (entry) =>
                entry.kind === 'episode' && entry.parent_id === season.id,
            )
            .sort(byNumber),
        );
      const file = query.get('file_id') ?? item.fileId;
      const last = order.findLastIndex(
        (entry) => entry === item || entry.fileId === file,
      );
      const next = order.includes(item)
        ? order.slice(last + 1).find((entry) => entry.available !== false)
        : undefined;
      return json({
        next: next
          ? {
              id: next.id,
              title: next.title,
              show: s.library.find((entry) => entry.id === show).title,
              season: parent(next).sort_number,
              number: next.sort_number,
            }
          : null,
      });
    }
    if (action === 'manager-episodes')
      return json({
        items: s.library
          .filter(
            (episode) =>
              episode.kind === 'episode' &&
              episode.parent_id === item.parent_id,
          )
          .map((episode, i) => ({
            id: episode.id,
            season: item.metadata.season_number,
            episode: i + 1,
            metadata: { name: episode.title },
          })),
        mappings: (item.mappings ?? [item.id]).map((id) => ({
          id,
          state: 'confirmed',
        })),
      });
    if (action === 'episode-mapping') {
      item.mappings = body.episode_ids;
      return json({ saved: true });
    }
    if (['analyze', 'analysis', 'refresh', 'match'].includes(action))
      return json({ queued: true });
    if (!action) {
      const shown = { ...item };
      delete shown.keep;
      return json({
        ...shown,
        status: statusOf(s, item),
        backdrop_url: backdrop(item),
        ...(item.kind === 'show'
          ? { ended: item.metadata.status === 'ended' }
          : {}),
        ...(viewer(s).role === 'admin'
          ? (({ own, by, within }) => ({
              metadata_refreshable: !!(
                item.metadata?.tmdb_id || item.metadata?.tvdb_id
              ),
              keep: own,
              kept_by: by,
              kept_within: within,
            }))(protection(s.library, item))
          : {}),
        files: [
          {
            id: item.fileId,
            edition: item.kind === 'movie' ? 'Theatrical' : '',
            present: item.available !== false,
            path: `/media/${item.kind}/${item.title}.mp4`,
            probe: {
              format: { duration: String(item.duration) },
              streams: [
                {
                  codec_type: 'video',
                  codec_name: 'h264',
                  width: 1920,
                  height: 1080,
                },
                {
                  codec_type: 'audio',
                  codec_name: 'aac',
                  tags: { language: 'eng' },
                },
              ],
            },
          },
        ],
        local_trailers: [],
      });
    }
  }
  if (path === '/me/home') {
    const cards = (items) =>
      paged(items, query).map((item) => ({
        ...card(item),
        last_played: now() - 3600,
      }));
    return json({
      continue_watching: cards(
        s.library.filter(
          (item) =>
            item.position > 0 && ['movie', 'episode'].includes(item.kind),
        ),
      ),
      next_up: cards(
        s.library
          .filter(
            (item) =>
              item.kind === 'episode' &&
              item.metadata.season_number === 1 &&
              item.metadata.episode_number === 2,
          )
          .slice(0, 6),
      ),
      watch_later: cards(
        s.library.filter((item) => s.mediaStates[item.id]?.watch_later),
      ),
      favorites: cards(
        s.library.filter((item) => s.mediaStates[item.id]?.favorite),
      ),
    });
  }
  if (path === '/me/statistics' || path === '/admin/statistics')
    return json(statistics(query, s.users));
  if (path === '/me/history' || path === '/admin/history')
    return json({
      items: s.library
        .filter((item) => ['movie', 'episode', 'track'].includes(item.kind))
        .slice(0, 18)
        .map((item, i) => ({
          id: `history-${i}`,
          media_id: item.id,
          kind: item.kind,
          title: item.title,
          edition: '',
          user_id: viewer(s).id,
          username: viewer(s).username,
          device: i % 2 ? 'Living room' : 'Chrome',
          started_at: now() - (i + 1) * 3600,
          updated_at: now() - i * 3600,
          ended_at: i === 0 ? null : now() - i * 3600,
          position: item.duration * 0.7,
          duration: item.duration,
          played_seconds: item.duration * 0.7,
          state: i === 0 ? 'playing' : 'ended',
        })),
      next_before: null,
    });
  const playlistView = (p) => {
    const me = viewer(s);
    const owns = p.owner_id === me.id;
    return {
      id: p.id,
      name: p.name,
      description: p.description,
      owner_id: p.owner_id,
      owner: p.owner,
      revision: p.revision,
      favorite: p.favorite,
      count: p.items.length,
      access: p.access,
      sort_mode: p.sort_mode,
      sort_direction: p.sort_direction,
      is_owner: owns,
      can_add: owns || ['add', 'edit'].includes(p.access),
      can_edit: owns || p.access === 'edit',
    };
  };
  const playlistVisible = (p) =>
    p.owner_id === viewer(s).id || p.access !== 'private';
  const playlistName = (name, except) => {
    const clash = s.playlists.some(
      (p) =>
        p !== except &&
        p.owner_id === viewer(s).id &&
        p.name.toLowerCase() === name.toLowerCase(),
    );
    return clash
      ? fail(409, 'You already have a playlist with this name')
      : null;
  };
  if (path === '/playlists') {
    if (method === 'POST') {
      const clash = playlistName(body.name);
      if (clash) return clash;
      const id = `playlist-${++s.sequence}`;
      s.playlists.push({
        id,
        name: body.name,
        description: '',
        owner_id: viewer(s).id,
        owner: viewer(s).username,
        revision: 1,
        favorite: false,
        access: 'private',
        sort_mode: 'manual',
        sort_direction: 'asc',
        items: [],
      });
      return json({ id });
    }
    const track = query.get('track');
    return json({
      items: s.playlists
        .filter(playlistVisible)
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((p) => ({
          ...playlistView(p),
          ...(track && { contains: p.items.some((i) => i.id === track) }),
        })),
    });
  }
  const playlist = path.match(
    /^\/playlists\/([^/]+)(?:\/(favorite)|\/items(?:\/([^/]+)(\/move)?)?)?$/,
  );
  if (playlist) {
    const p = s.playlists.find((p) => p.id === playlist[1]);
    if (!p || !playlistVisible(p)) return fail(404, 'Playlist not found');
    const rights = playlistView(p);
    const media = playlist[3] && decodeURIComponent(playlist[3]);
    if (path.endsWith('/favorite')) {
      p.favorite = body.favorite ?? !p.favorite;
      return json(rights);
    }
    if (path.endsWith('/items')) {
      if (!rights.can_add) return fail(403, 'Not allowed');
      const added = [...new Set(body.items)]
        .filter((id) => !p.items.some((i) => i.id === id))
        .map((id) => s.library.find((i) => i.id === id))
        .filter(Boolean);
      p.items.push(...added);
      for (const item of added) (p.added ??= {})[item.id] = now();
      if (added.length) p.revision++;
      return json({ added: added.length, revision: p.revision });
    }
    if (media) {
      if (!rights.can_edit) return fail(403, 'Not allowed');
      const moved = p.items.find((i) => i.id === media);
      if (!moved) return fail(404, 'Track not found');
      p.items = p.items.filter((i) => i !== moved);
      if (playlist[4]) {
        const at = p.items.findIndex((i) => i.id === body.before);
        p.items.splice(at < 0 ? p.items.length : at, 0, moved);
      }
      p.revision++;
      return json({ revision: p.revision });
    }
    if (method === 'DELETE') {
      if (!rights.is_owner) return fail(403, 'Not allowed');
      s.playlists = s.playlists.filter((item) => item !== p);
      return json({ deleted: true });
    }
    if (method === 'PATCH') {
      if (
        body.sort_mode !== undefined || body.sort_direction !== undefined
          ? !rights.can_edit
          : !rights.is_owner
      )
        return fail(403, 'Not allowed');
      if (body.name !== undefined) {
        const clash = playlistName(body.name, p);
        if (clash) return clash;
      }
      for (const key of ['name', 'access', 'sort_mode', 'sort_direction'])
        if (body[key] !== undefined) p[key] = body[key];
      p.revision++;
      return json({ revision: p.revision });
    }
    return json({
      ...rights,
      items: paged(p.items, query).map((item) => {
        const album = s.library.find((entry) => entry.id === item.parent_id);
        const artist = s.library.find((entry) => entry.id === album?.parent_id);
        return {
          ...card(item),
          album: album?.title ?? null,
          artist: artist?.title ?? null,
          artist_id: artist?.id ?? null,
          added_at: p.added?.[item.id] ?? 1000 + p.items.indexOf(item),
        };
      }),
    });
  }
  // Service scenarios can remove Seerr or a manager.
  if (path === '/seerr/status') {
    const configured = s.services.some((item) => item.kind === 'seerr');
    return json({ configured, ready: configured });
  }
  if (path === '/requests/capabilities')
    return json({ movies: true, tv: true, music: true });
  if (path === '/seerr/requests') {
    if (method === 'POST') {
      const media = s.discover.find(
        (item) =>
          item.mediaType === body.media_type && item.id === body.media_id,
      );
      if (!media) return fail(404, 'Title not found');
      const request = {
        id: ++s.sequence,
        status: 2,
        createdAt: iso(),
        type: media.mediaType,
        requestedBy: {
          id: s.users.indexOf(viewer(s)) + 1,
          username: viewer(s).username,
        },
        seasons: (body.seasons ?? []).map((seasonNumber) => ({
          seasonNumber,
          status: 2,
        })),
        media: { tmdbId: media.id, mediaType: media.mediaType, status: 3 },
      };
      s.requests.unshift(request);
      media.mediaInfo.status = 3;
      media.mediaInfo.requests.push(request);
      media.mediaInfo.seasons.push(
        ...request.seasons.map((season) => ({ ...season, status: 3 })),
      );
      c.emit('request.changed', { id: request.id });
      return json(request);
    }
    const results =
      viewer(s).role === 'admin'
        ? s.requests
        : s.requests.filter(
            (item) => item.requestedBy.username === viewer(s).username,
          );
    return json({
      pageInfo: { pages: 1, page: 1, results: results.length, pageSize: 20 },
      results,
    });
  }
  const request = path.match(
    /^\/seerr\/requests\/(\d+)\/(approve|decline|cancel|retry)$/,
  );
  if (request) {
    const item = s.requests.find((item) => item.id === Number(request[1]));
    if (!item) return fail(404, 'Request not found');
    item.status = request[2] === 'approve' ? 2 : request[2] === 'retry' ? 1 : 3;
    const media = s.discover.find(
      (m) => m.id === item.media.tmdbId && m.mediaType === item.type,
    );
    media.mediaInfo.status = item.status === 2 ? 3 : 1;
    item.media.status = media.mediaInfo.status;
    media.mediaInfo.requests = media.mediaInfo.requests.filter(
      (r) => r.id !== item.id || item.status !== 3,
    );
    return json(item);
  }
  if (path.startsWith('/seerr/profiles/'))
    return json({
      locked: false,
      items: [
        {
          name: 'HD-1080p',
          default: true,
          profile: {
            source: 'custom',
            service_id: path.endsWith('tv')
              ? 'manager-sonarr'
              : 'manager-radarr',
            profile_id: 1,
          },
        },
        {
          name: 'UHD-2160p',
          default: false,
          profile: {
            source: 'custom',
            service_id: path.endsWith('tv')
              ? 'manager-sonarr'
              : 'manager-radarr',
            profile_id: 2,
          },
        },
      ],
    });
  if (path === '/seerr/search' || path.startsWith('/seerr/discover/')) {
    const feed = path.split('/').at(-1);
    let items = s.discover.filter((item) =>
      feed === 'movies' || feed === 'upcoming'
        ? item.mediaType === 'movie'
        : feed === 'tv' || feed === 'upcoming-tv'
          ? item.mediaType === 'tv'
          : true,
    );
    if (query.get('q'))
      items = items.filter((item) =>
        (item.title ?? item.name)
          .toLowerCase()
          .includes(query.get('q').toLowerCase()),
      );
    return json({
      results: items.map((item) =>
        inLibrary(s, item) ? { ...item, inLibrary: true } : item,
      ),
      page: Number(query.get('page') ?? 1),
      totalPages: 1,
      totalResults: items.length,
    });
  }
  const detail = path.match(/^\/seerr\/(movie|tv)\/(\d+)(\/recommendations)?$/);
  if (detail) {
    const media = s.discover.find(
      (item) => item.mediaType === detail[1] && item.id === Number(detail[2]),
    );
    if (!media) return fail(404, 'Title not found');
    return json(
      detail[3]
        ? {
            results: s.discover
              .filter((item) => item.mediaType === detail[1] && item !== media)
              .slice(0, 12)
              .map((item) =>
                inLibrary(s, item) ? { ...item, inLibrary: true } : item,
              ),
            page: 1,
            totalPages: 1,
            totalResults: 12,
          }
        : media,
    );
  }
  if (path === '/acquisition/services')
    return json({
      items: s.services
        .filter((item) => ['radarr', 'sonarr', 'lidarr'].includes(item.kind))
        .map((item) => ({
          id: item.id,
          name: item.kind[0].toUpperCase() + item.kind.slice(1),
          kind: item.kind,
          ready: true,
        })),
    });
  // The user's latest request for an album or an artist's new releases.
  const latest = (externalId) => {
    const request = s.musicRequests.find(
      (r) => r.external_id === externalId && r.user_id === viewer(s).id,
    );
    return request ? { id: request.id, state: request.state } : null;
  };
  const albumView = (album) => {
    const rest = { ...album };
    delete rest.feeds;
    delete rest.art;
    return { ...rest, request: latest(album.external_id) };
  };
  const artistView = (artist) => {
    const rest = { ...artist };
    delete rest.art;
    return {
      ...rest,
      request: latest(artist.id),
      album_count: s.music.albums.filter(
        (album) => album.artist_id === artist.id && album.requestable,
      ).length,
    };
  };
  const newest = (a, b) => b.date.localeCompare(a.date);
  const lidarrArtists = () => s.music.artists.filter((a) => a.in_lidarr);
  const musicFeed = path.match(
    /^\/acquisition\/music\/feeds\/(missing|similar|trending)$/,
  );
  if (musicFeed) {
    const feed = musicFeed[1];
    const held = new Set(lidarrArtists().map((artist) => artist.id));
    const items =
      feed === 'missing'
        ? s.music.albums
            .filter(
              (album) =>
                held.has(album.artist_id) &&
                album.requestable &&
                !album.in_library,
            )
            .sort(newest)
        : s.music.albums.filter((album) => album.feeds.includes(feed));
    return json({
      items: items.map(albumView),
      artist:
        feed === 'similar'
          ? { id: lidarrArtists()[0].id, name: lidarrArtists()[0].name }
          : null,
    });
  }
  const musicCover = path.match(/^\/acquisition\/music\/covers\/([^/]+)$/);
  if (musicCover) {
    const album = s.music.albums.find((a) => a.external_id === musicCover[1]);
    if (!album?.cover) return fail(404, 'No cover');
    return c.image(artwork('album', album.art));
  }
  const artistImage = path.match(
    /^\/acquisition\/music\/artists\/([^/]+)\/image$/,
  );
  if (artistImage) {
    const artist = s.music.artists.find((a) => a.id === artistImage[1]);
    if (!artist?.image) return fail(404, 'No picture');
    return c.image(artwork('artist', artist.art));
  }
  const monitor = path.match(
    /^\/acquisition\/music\/artists\/([^/]+)\/monitor$/,
  );
  if (monitor && method === 'DELETE') {
    const artist = s.music.artists.find((a) => a.id === monitor[1]);
    if (!artist?.in_lidarr) return fail(404, 'Artist not found');
    artist.monitored = false;
    return json({ saved: true });
  }
  const musicArtist = path.match(/^\/acquisition\/music\/artists\/([^/]+)$/);
  if (musicArtist) {
    const artist = s.music.artists.find((a) => a.id === musicArtist[1]);
    if (!artist) return fail(404, 'Artist not found');
    const own = s.music.albums
      .filter((album) => album.artist_id === artist.id)
      .sort(newest);
    return json({
      artist: artistView(artist),
      albums: own.filter((album) => album.requestable).map(albumView),
      other: own.filter((album) => !album.requestable).map(albumView),
      profile: s.music.profile,
    });
  }
  const musicAlbum = path.match(/^\/acquisition\/music\/albums\/([^/]+)$/);
  if (musicAlbum) {
    const album = s.music.albums.find((a) => a.external_id === musicAlbum[1]);
    if (!album) return fail(404, 'Album not found');
    const words = [
      'Daybreak',
      'Open Roads',
      'The Long Way',
      'Still Waters',
      'Afterglow',
      'Harbor Song',
      'Paper Lanterns',
      'Low Light',
      'Signal Fire',
      'Crossing',
      'Night Swim',
      'Homeward',
      'Weathervane',
      'Undertow',
    ];
    const tracks = Array.from({ length: album.track_count }, (_, i) => ({
      disc: 1,
      number: i + 1,
      title: words[(i + album.art) % words.length],
      length: 150 + ((i * 37 + album.art * 11) % 190),
    }));
    return json({
      ...albumView(album),
      label: 'Northstar Records',
      format: album.type === 'Single' ? 'Digital Media' : 'CD',
      edition: album.in_library ? 'Standard edition' : null,
      duration: tracks.reduce((sum, track) => sum + track.length, 0),
      tracks,
    });
  }
  if (path === '/acquisition/music/search') {
    const term = (query.get('term') ?? '').trim().toLowerCase();
    const fold = (text) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
    const artists = s.music.artists
      .filter((artist) => artist.name.toLowerCase().includes(term))
      .map(artistView);
    const top =
      artists[0] && fold(artists[0].name) === fold(term) ? artists[0] : null;
    const titled = s.music.albums
      .filter(
        (album) =>
          album.title.toLowerCase().includes(term) &&
          album.artist_id !== top?.id,
      )
      .sort(newest);
    return json({
      artist: top,
      artists: top ? artists.slice(1) : artists,
      albums: top
        ? s.music.albums
            .filter((album) => album.artist_id === top.id && album.requestable)
            .sort(newest)
            .map(albumView)
        : [],
      matches: titled.filter((album) => album.requestable).map(albumView),
      excluded: titled.filter((album) => !album.requestable).map(albumView),
    });
  }
  if (path === '/acquisition/requests') {
    if (method === 'POST') {
      const target = body.target ?? 'item';
      const item =
        target === 'artist'
          ? s.music.artists.find((a) => a.id === body.external_id)
          : s.music.albums.find((a) => a.external_id === body.external_id);
      if (!item)
        return fail(
          404,
          target === 'artist' ? 'Artist not found' : 'Album not found',
        );
      if (target === 'item' && !item.requestable)
        return fail(
          409,
          `Lidarr's ${s.music.profile} metadata profile leaves out ${item.type.toLowerCase()} releases`,
        );
      const existing = s.musicRequests.find(
        (r) =>
          r.external_id === body.external_id &&
          r.user_id === viewer(s).id &&
          !['denied', 'cancelled', 'failed'].includes(r.state) &&
          !(target === 'artist' && r.state === 'requested'),
      );
      if (existing) return json({ id: existing.id, state: existing.state });
      const approved = viewer(s).role === 'admin';
      const request = {
        id: `music-request-${++s.sequence}`,
        external_id: body.external_id,
        title: target === 'artist' ? item.name : item.title,
        target,
        artist: target === 'artist' ? item.name : item.artist,
        artist_id: target === 'artist' ? item.id : item.artist_id,
        state: approved ? 'requested' : 'pending',
        created_at: now(),
        error: null,
        username: viewer(s).username,
        user_id: viewer(s).id,
        service: 'Lidarr',
        kind: 'lidarr',
        attention: null,
      };
      if (approved && target === 'artist')
        Object.assign(item, { in_lidarr: true, monitored: true });
      s.musicRequests.unshift(request);
      return json({ id: request.id, state: request.state });
    }
    return json({
      items:
        viewer(s).role === 'admin'
          ? s.musicRequests
          : s.musicRequests.filter((r) => r.user_id === viewer(s).id),
      page: 1,
      pages: 1,
    });
  }
  const musicRequest = path.match(/^\/acquisition\/requests\/([^/]+)$/);
  if (musicRequest && method === 'POST') {
    const item = s.musicRequests.find((r) => r.id === musicRequest[1]);
    if (!item) return fail(404, 'Request not found');
    item.state = { approve: 'requested', deny: 'denied', cancel: 'cancelled' }[
      body.action
    ];
    item.error = null;
    if (item.target === 'artist' && item.state === 'requested')
      Object.assign(
        s.music.artists.find((artist) => artist.id === item.artist_id) ?? {},
        { in_lidarr: true, monitored: true },
      );
    return json({ saved: true });
  }
  if (path === '/metadata/search')
    return json({
      items: s.library
        .filter(
          (item) =>
            item.kind === query.get('kind') &&
            item.title
              .toLowerCase()
              .includes((query.get('q') ?? '').toLowerCase()),
        )
        .slice(0, 8)
        .map((item) => ({
          service_id: 'manager-radarr',
          service_generation: 'preview',
          source: 'tmdb',
          external_id: item.id,
          title: item.title,
          year: String(item.year),
          overview: item.overview,
        })),
    });
  if (path.startsWith('/metadata/')) return json({ saved: true });
  return false;
}

const paged = (items, query) => {
  const offset = Number(query.get('offset') ?? 0);
  return items.slice(
    offset,
    query.has('limit') ? offset + Number(query.get('limit')) : undefined,
  );
};

export async function onlineApi(s, c) {
  const { path, method, query, body, json, fail } = c;
  const platform = path.match(/^\/online\/(youtube|twitch|kick)(?:\/(.*))?$/);
  if (!platform) return false;
  const [, kind, action] = platform;
  if (!action) {
    if (method === 'DELETE') s.connected[kind] = false;
    if (kind === 'kick')
      return json({
        connected: s.connected.kick,
        configured: true,
        total: s.kick.length,
        at: now(),
        items: s.kick
          .filter((item) => !query.has('live') || item.live || item.error)
          .map((item) => ({ ...item, updated_at: now() })),
      });
    return json({
      configured: s.providerConfig[kind]?.configured ?? true,
      linking_available: true,
      linking_url: `${c.origin}/__mock/connect/${kind}`,
      downloads_enabled: s.youtubeConfig.youtube_downloads,
      quota: { blocked: false },
      account: {
        status: s.connected[kind] ? 'connected' : 'disconnected',
        display_name: admin.username,
        external_id: 'preview',
        avatar_url: art('person', 0),
        updated_at: now(),
      },
      sync: {
        last_complete: now(),
        next_run: now() + 60,
        error: null,
        in_progress: false,
      },
    });
  }
  if (['connect', 'sync', 'authorization', 'data'].includes(action)) {
    if (action === 'connect') s.connected[kind] = true;
    if (action === 'data' && method === 'DELETE') {
      if (kind === 'youtube') s.videos = [];
      if (kind === 'kick') s.kick = [];
      if (kind === 'twitch') s.twitch = [];
    }
    c.emit(`${kind}.sync`, { last_complete: now() });
    return json({ url: `${c.origin}/__mock/connect/${kind}`, queued: true });
  }
  if (kind === 'twitch' && action === 'feed')
    return json({
      total: s.twitch.length,
      items: paged(
        s.twitch.toSorted((a, b) => b.viewers - a.viewers),
        query,
      ).map((item) => ({ ...item, fetched_at: now() })),
    });
  if (kind === 'kick' && action === 'channels' && method === 'POST') {
    const slug = body.channel
      .replace(/^https?:\/\/(www\.)?kick\.com\//, '')
      .replace(/\/$/, '');
    if (!s.kick.some((item) => item.slug === slug))
      s.kick.push({
        slug,
        display_name: slug,
        title: 'Offline',
        category: '',
        live: false,
        viewers: 0,
        profile_image_url: art('person', 2),
        updated_at: now(),
        error: null,
      });
    return json({ slug });
  }
  if (
    kind === 'kick' &&
    action.startsWith('channels/') &&
    method === 'DELETE'
  ) {
    s.kick = s.kick.filter(
      (item) => item.slug !== decodeURIComponent(action.slice(9)),
    );
    return json({ deleted: true });
  }
  if (kind !== 'youtube') return false;
  if (action === 'home')
    return json({
      continue_watching: s.videos.filter(
        (v) => v.positionSeconds > 0 && !v.isWatched,
      ),
      next_up: s.videos
        .filter(
          (v) =>
            !v.isWatched &&
            !v.isUpcoming &&
            !v.isLive &&
            v.positionSeconds <= 1,
        )
        .slice(0, 7),
    });
  if (action === 'browse') {
    const q = body?.query ?? {};
    let items = s.videos;
    if (q.search)
      items = items.filter((v) =>
        v.title.toLowerCase().includes(q.search.toLowerCase()),
      );
    if (q.channelId) items = items.filter((v) => v.channelId === q.channelId);
    if (q.watchStates?.length)
      items = items.filter((v) =>
        q.watchStates.includes(
          v.isWatched
            ? 'watched'
            : v.positionSeconds > 0
              ? 'in_progress'
              : 'unwatched',
        ),
      );
    if (!q.includeShorts) items = items.filter((v) => !v.isShort);
    if (!q.includeLive) items = items.filter((v) => !v.isLive);
    if (!q.includeLiveReplays) items = items.filter((v) => !v.isLiveReplay);
    if (!q.includeUpcoming) items = items.filter((v) => !v.isUpcoming);
    if (q.durationFilter === 'under_10')
      items = items.filter((v) => v.durationSeconds < 600);
    if (q.durationFilter === '10_plus')
      items = items.filter((v) => v.durationSeconds >= 600);
    if (q.durationFilter === '30_plus')
      items = items.filter((v) => v.durationSeconds >= 1800);
    if (q.downloadFilter === 'downloaded')
      items = items.filter((v) => v.download?.status === 'ready');
    if (q.publishedFilter === '7_days' || q.publishedFilter === '30_days')
      items = items.filter(
        (v) =>
          Date.parse(v.publishedAt) >=
          (now() - (q.publishedFilter === '7_days' ? 7 : 30) * 86400) * 1000,
      );
    items = [...items].sort(
      (a, b) =>
        (q.sortField === 'channel'
          ? a.channelName.localeCompare(b.channelName)
          : q.sortField === 'duration'
            ? a.durationSeconds - b.durationSeconds
            : Date.parse(a.publishedAt) - Date.parse(b.publishedAt)) *
        (q.sortDirection === 'asc' ? 1 : -1),
    );
    const count = (predicate) => s.videos.filter(predicate).length;
    return json({
      items,
      page: body?.page ?? 1,
      pageSize: body?.pageSize ?? 60,
      hasMore: false,
      counts: {
        all: s.videos.length,
        unwatched: count((v) => !v.isWatched),
        inProgress: count((v) => v.positionSeconds > 0 && !v.isWatched),
        watched: count((v) => v.isWatched),
        shorts: count((v) => v.isShort),
        live: count((v) => v.isLive),
        liveReplays: count((v) => v.isLiveReplay),
        upcoming: count((v) => v.isUpcoming),
        subscribedChannelCount: 3,
      },
      channels: [0, 1, 2].map((i) => ({
        channelId: `channel-${i}`,
        title: ['Field Notes', 'Night Studio', 'Open Roads'][i],
      })),
    });
  }
  if (action === 'resolve') {
    const id = body.video_id ?? body.videoId;
    let video = s.videos.find((v) => v.videoId === id);
    if (!video) {
      video = { ...s.videoTemplate, videoId: id, title: `Added video ${id}` };
      s.videos.unshift(video);
    }
    return json(video);
  }
  if (action === 'watchlists') {
    if (method === 'POST') {
      const id = ++s.sequence;
      s.watchlists.push({
        id,
        name: body.name,
        isDefault: false,
        autoDownload: false,
        autoRemoveWatched: false,
        sortMode: 'manual',
        sortDirection: 'asc',
        createdAt: iso(),
        updatedAt: iso(),
        items: [],
      });
      return json(id);
    }
    const videos = query.get('videos');
    const read =
      s.watchlists.find((list) => String(list.id) === videos) ??
      s.watchlists[0];
    return json(
      s.watchlists.map((list) =>
        videos === null || (videos !== 'none' && list === read)
          ? list
          : {
              ...list,
              partial: true,
              items: list.items.map(({ video, manualPosition }) => ({
                video: { videoId: video.videoId },
                manualPosition,
                metadataPending: true,
              })),
            },
      ),
    );
  }
  const listRoute = action.match(
    /^watchlists\/(\d+)(?:\/(items|order)(?:\/([^/]+)(\/move)?)?)?$/,
  );
  if (listRoute) {
    const list = s.watchlists.find((item) => item.id === Number(listRoute[1]));
    if (!list) return fail(404, 'Watchlist not found');
    if (!listRoute[2]) {
      if (method === 'DELETE')
        s.watchlists = s.watchlists.filter((item) => item !== list);
      if (method === 'PUT') Object.assign(list, body, { updatedAt: iso() });
      return json(list);
    }
    if (listRoute[2] === 'order') {
      list.items.sort(
        (a, b) =>
          body.videoIds.indexOf(a.videoId) - body.videoIds.indexOf(b.videoId),
      );
      list.items.forEach((item, i) => (item.manualPosition = i));
      list.updatedAt = iso();
      return json({ saved: true });
    }
    if (listRoute[4]) {
      const item = list.items.find((entry) => entry.videoId === listRoute[3]);
      const target = s.watchlists.find(
        (entry) => entry.id === body.watchlistId,
      );
      if (!target || target === list)
        return fail(400, 'Choose another watchlist');
      if (!item) return fail(409, 'The video is no longer in this watchlist');
      list.items = list.items.filter((entry) => entry !== item);
      if (!target.items.some((entry) => entry.videoId === item.videoId)) {
        target.items.push({
          ...item,
          manualPosition:
            Math.max(-1, ...target.items.map((entry) => entry.manualPosition)) +
            1,
        });
        if (target.autoDownload && !item.video.download)
          simulateDownload(item.video, c.emit);
      }
      list.updatedAt = target.updatedAt = iso();
      return json({ moved: true, autoDownloadError: null });
    }
    if (method === 'DELETE') {
      list.items = list.items.filter((item) => item.videoId !== listRoute[3]);
      list.updatedAt = iso();
      return json({ deleted: true });
    }
    const video = s.videos.find((v) => v.videoId === body.videoId);
    if (!video) return fail(404, 'Video not found');
    const existing = list.items.find((item) => item.videoId === video.videoId);
    if (!existing) {
      list.items.push({
        videoId: video.videoId,
        video,
        manualPosition: body.manualPosition ?? list.items.length,
        addedAt: iso(),
      });
      list.updatedAt = iso();
      if (list.autoDownload && !video.download)
        video.download = {
          videoId: video.videoId,
          status: 'ready',
          fileSizeBytes: 540 * 1024 ** 2,
          pinned: false,
          widthPixels: 1920,
          heightPixels: 1080,
          frameRate: 30,
          requestedAt: iso(),
        };
    }
    return json({
      video,
      added: !existing,
      manualPosition: body.manualPosition,
    });
  }
  const videoRoute = action.match(/^videos\/([^/]+)(\/download)?$/);
  if (videoRoute) {
    const video = s.videos.find((v) => v.videoId === videoRoute[1]);
    if (!video) return fail(404, 'Video not found');
    if (videoRoute[2]) {
      if (method === 'POST') simulateDownload(video, c.emit);
      if (method === 'DELETE') video.download = null;
      return json({
        download: video.download
          ? { state: video.download.status, size: video.download.fileSizeBytes }
          : null,
      });
    }
    if (method === 'PUT') {
      if (body.watched !== undefined) {
        video.isWatched = body.watched;
        if (!body.watched) video.positionSeconds = body.position ?? 0;
        video.watchedPercentage = body.watched
          ? 100
          : (video.positionSeconds / video.durationSeconds) * 100 || 0;
        if (body.watched)
          for (const list of s.watchlists)
            if (list.autoRemoveWatched) {
              list.items = list.items.filter(
                (item) => item.videoId !== video.videoId,
              );
              list.updatedAt = iso();
            }
      }
      if (video.download && body.pinned !== undefined)
        video.download.pinned = body.pinned;
    }
    return json(video);
  }
  return false;
}
