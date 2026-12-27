import type { CardKind } from './card-grid-zoom';
import { firstScreenCards } from './card-mounting.svelte';

// A card's layout width never changes, so neither does the height it was last
// measured at, whatever the size of its grid on screen.
const heights = new Map<string, number>();
const typicalHeights: Record<CardKind, number> = { poster: 400, video: 285 };

/**
 * Leaves out the content of cards more than a screen away from the visible
 * part of their scroller. Style, layout and page changes then cost the same
 * however long the grid is.
 */
export function skipOffscreenCards(
  grid: HTMLElement,
  { kind, reach }: { kind: CardKind; reach?: (index: number) => void },
) {
  const root = grid.closest<HTMLElement>('[data-feed-scroll]');
  const known = new Set<HTMLElement>();

  const heightOf = (card: HTMLElement) =>
    heights.get(card.dataset.layoutKey ?? '') ?? typicalHeights[kind];

  function hide(card: HTMLElement, height: number) {
    card.style.minHeight = `${height}px`;
    card.dataset.offscreen = '';
  }

  function show(cards: HTMLElement[], above: boolean) {
    const anchor =
      above && root
        ? [...known].find(
            (card) =>
              card.getBoundingClientRect().bottom >
              root.getBoundingClientRect().top,
          )
        : undefined;
    const before = anchor?.getBoundingClientRect().top;
    for (const card of cards) {
      delete card.dataset.offscreen;
      card.style.removeProperty('min-height');
    }
    if (root && anchor && before !== undefined) {
      const moved = anchor.getBoundingClientRect().top - before;
      if (Math.abs(moved) >= 0.5) root.scrollTop += moved;
    }
  }

  const observer = new IntersectionObserver(
    (entries) => {
      const shown: HTMLElement[] = [];
      const measured: [HTMLElement, number][] = [];
      let above = false;
      for (const {
        target,
        isIntersecting,
        boundingClientRect,
        rootBounds,
      } of entries) {
        const card = target as HTMLElement;
        const offscreen = 'offscreen' in card.dataset;
        if (isIntersecting) {
          if (card.dataset.cardPlaceholder) {
            reach?.(Number(card.dataset.cardPlaceholder));
            continue;
          }
          if (!offscreen) continue;
          shown.push(card);
          above ||=
            rootBounds !== null &&
            boundingClientRect.top < rootBounds.top + rootBounds.height / 3;
        } else if (
          !offscreen &&
          rootBounds?.height &&
          boundingClientRect.height &&
          !card.contains(document.activeElement)
        ) {
          measured.push([
            card,
            Number.parseFloat(getComputedStyle(card).height),
          ]);
        }
      }
      for (const [card, height] of measured) {
        if (!height) continue;
        if (card.dataset.layoutKey) heights.set(card.dataset.layoutKey, height);
        typicalHeights[kind] = height;
        hide(card, height);
      }
      if (shown.length) show(shown, above);
    },
    { root, rootMargin: '100% 0px' },
  );

  function cardsBefore() {
    let count = 0;
    for (const other of (root ?? document).querySelectorAll(
      '[data-card-grid]',
    )) {
      if (other === grid) break;
      count += other.childElementCount;
    }
    return count;
  }

  function register() {
    for (const card of known)
      if (card.parentElement !== grid) {
        known.delete(card);
        observer.unobserve(card);
      }
    if (known.size === grid.childElementCount) return;
    let index = cardsBefore();
    for (const card of grid.children) {
      index++;
      if (!(card instanceof HTMLElement) || known.has(card)) continue;
      known.add(card);
      if (index > firstScreenCards) hide(card, heightOf(card));
      observer.observe(card);
    }
  }
  register();
  const mutations = new MutationObserver(register);
  mutations.observe(grid, { childList: true });
  return {
    destroy() {
      observer.disconnect();
      mutations.disconnect();
    },
  };
}
