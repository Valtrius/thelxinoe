import { pageSettled } from './page-readiness';

// More cards than any first screen shows.
export const firstScreenCards = 48;
// Mounting this many takes a fraction of a frame.
const cardsPerFrame = 4;

/**
 * How many of a long list's cards are mounted: a first screen with the page,
 * then the rest a few per frame, or as soon as the reader gets near them.
 */
export class CardMounting {
  count = $state(firstScreenCards);

  constructor(total: () => number) {
    $effect(() => {
      if (this.count >= total()) return;
      let stopped = false;
      let frame = 0;
      let task: ReturnType<typeof setTimeout> | undefined;
      void pageSettled().then(() => {
        if (stopped) return;
        frame = requestAnimationFrame(() => {
          task = setTimeout(() => (this.count += cardsPerFrame));
        });
      });
      return () => {
        stopped = true;
        cancelAnimationFrame(frame);
        clearTimeout(task);
      };
    });
  }

  readonly reach = (index: number) => {
    this.count = Math.max(this.count, index + firstScreenCards / 2);
  };
}
