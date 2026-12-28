import type { KickFeed } from './api';

/** Failed channels are always among the changes, so one that is missing has recovered. */
export function mergeKickChannels(
  known: KickFeed['items'],
  changes: KickFeed['items'],
): KickFeed['items'] {
  const changed = new Map(changes.map((channel) => [channel.slug, channel]));
  const kept = known.map((channel) => {
    const next = changed.get(channel.slug);
    changed.delete(channel.slug);
    return next ?? (channel.error ? { ...channel, error: null } : channel);
  });
  return [...kept, ...changed.values()];
}
