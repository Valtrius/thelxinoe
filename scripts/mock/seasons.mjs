const present = (episode) => !!episode.id && episode.available;
const resuming = (episodes) => {
  const left = episodes.filter((e) => present(e) && !e.watched);
  return left.find((e) => e.position > 0) ?? left[0];
};
function summary(episodes, now) {
  const counts = {
    total: episodes.length,
    watched: episodes.filter((e) => e.watched).length,
    available: 0,
    downloading: 0,
    missing: 0,
    unavailable: 0,
    upcoming: 0,
    premiere: null,
  };
  for (const { available, status, air_date } of episodes) {
    const state = available ? 'available' : status?.state;
    if (state === 'available') counts.available++;
    else if (['downloading', 'queued'].includes(state)) counts.downloading++;
    else if (state === 'upcoming' || air_date > now) counts.upcoming++;
    else if (['missing', 'unmonitored'].includes(state)) counts.missing++;
    else counts.unavailable++;
  }
  if (counts.total && counts.upcoming === counts.total)
    counts.premiere =
      episodes
        .map((e) => e.air_date)
        .filter((at) => at !== null)
        .sort((a, b) => a - b)[0] ?? null;
  return counts;
}

/** Seasons as `/catalog/{id}/seasons?open=` answers them. */
export function openedSeasons(seasons, open) {
  const episodes = seasons
    .filter((season) => season.number > 0)
    .flatMap((season) => season.episodes);
  const later = episodes.slice(episodes.findLastIndex((e) => e.watched) + 1);
  const resumed = resuming(later) ?? later[0] ?? episodes.at(-1);
  const shown =
    seasons.find((season) => String(season.number) === open)?.number ??
    resumed?.season ??
    seasons[0]?.number;
  const now = Date.now() / 1000;
  return {
    next:
      resuming(later) ?? resuming(episodes) ?? episodes.find(present) ?? null,
    seasons: seasons.map((season) => ({
      ...season,
      summary: summary(season.episodes, now),
      episodes: season.number === shown ? season.episodes : null,
    })),
  };
}
