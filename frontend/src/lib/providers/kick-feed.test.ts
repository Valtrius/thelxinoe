import { describe, expect, it } from 'vitest';
import type { KickFeed } from './api';
import { mergeKickChannels } from './kick-feed';

type Channel = KickFeed['items'][number];
const channel = (slug: string, viewers: number, error: string | null = null) =>
  ({ slug, viewers, error }) as Channel;

describe('mergeKickChannels', () => {
  it('replaces what changed, adds what is new and clears recovered failures', () => {
    expect(
      mergeKickChannels(
        [
          channel('kept', 1),
          channel('changed', 2),
          channel('recovered', 3, 'Unavailable'),
          channel('failing', 4, 'Unavailable'),
        ],
        [
          channel('failing', 4, 'Unavailable'),
          channel('changed', 20),
          channel('added', 5),
        ],
      ),
    ).toEqual([
      channel('kept', 1),
      channel('changed', 20),
      channel('recovered', 3),
      channel('failing', 4, 'Unavailable'),
      channel('added', 5),
    ]);
  });
});
