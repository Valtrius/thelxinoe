import { getAnimationDuration } from './motion';

// Laying out every card again for each frame of a window resize costs many
// times the frame. Until the size holds still, grids keep their layout and
// stretch as composited layers, and what follows them moves by as much.

const settleDelay = 150;
// Past this, stretched artwork looks soft and rows go missing at the bottom.
export const largestStretch = 1.5;

interface StretchedGrid {
  element: HTMLElement;
  // The part of the grid that a stretch keeps in place, from its top.
  origin: number;
  below: number;
  ratio: number;
  followers: HTMLElement[];
}

interface Stretch {
  grids: Map<HTMLElement, StretchedGrid>;
  styled: Set<HTMLElement>;
}

const stretches = new Map<HTMLElement, Stretch>();
const pendingLayouts = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | undefined;

function scrollerOf(element: HTMLElement) {
  return (
    element.closest<HTMLElement>('[data-feed-scroll]') ??
    document.documentElement
  );
}

function followersOf(grid: HTMLElement, scroller: HTMLElement) {
  const followers: HTMLElement[] = [];
  for (
    let node: Element | null = grid;
    node && node !== scroller;
    node = node.parentElement
  )
    for (
      let next = node.nextElementSibling;
      next;
      next = next.nextElementSibling
    )
      if (next instanceof HTMLElement) followers.push(next);
  return followers;
}

function begin(scroller: HTMLElement): Stretch {
  const { top, bottom } = scroller.getBoundingClientRect();
  const height = bottom - top;
  const grids = new Map<HTMLElement, StretchedGrid>();
  for (const element of scroller.querySelectorAll<HTMLElement>(
    '[data-card-grid]',
  )) {
    const rect = element.getBoundingClientRect();
    // Nothing above the reader shows, and moving it would move them.
    if (rect.bottom <= top || rect.top > bottom + height) continue;
    const origin = Math.max(0, top - rect.top);
    grids.set(element, {
      element,
      origin,
      below: rect.height - origin,
      ratio: 1,
      followers: followersOf(element, scroller),
    });
  }
  return { grids, styled: new Set() };
}

function draw({ grids, styled }: Stretch) {
  const shifts = new Map<HTMLElement, number>();
  for (const { element, origin, below, ratio, followers } of grids.values()) {
    if (ratio === 1 && !styled.has(element)) continue;
    if (!styled.has(element)) {
      styled.add(element);
      element.style.willChange = 'transform';
      const zoom = Number.parseFloat(element.style.zoom) || 1;
      element.style.transformOrigin = `0 ${origin / zoom}px`;
    }
    element.style.scale = String(ratio);
    for (const follower of followers)
      shifts.set(follower, (shifts.get(follower) ?? 0) + below * (ratio - 1));
  }
  for (const [follower, shift] of shifts) {
    if (!styled.has(follower)) {
      styled.add(follower);
      follower.style.willChange = 'transform';
    }
    follower.style.translate = `0 ${shift}px`;
  }
}

/**
 * Shows `grids` at `ratio` times the width they are laid out at. `layout` lays
 * them out once the size holds still. Returns false when the stretch would be
 * too large, for the caller to lay them out now.
 */
export function stretchGrids(
  grids: HTMLElement[],
  ratio: number,
  layout: () => void,
): boolean {
  if (ratio > largestStretch || ratio < 1 / largestStretch) return false;
  pendingLayouts.add(layout);
  clearTimeout(timer);
  timer = setTimeout(settleResize, settleDelay);
  const changed = new Set<Stretch>();
  for (const grid of grids) {
    const scroller = scrollerOf(grid);
    let stretch = stretches.get(scroller);
    if (!stretch) stretches.set(scroller, (stretch = begin(scroller)));
    const stretched = stretch.grids.get(grid);
    if (!stretched) continue;
    stretched.ratio = ratio;
    changed.add(stretch);
  }
  changed.forEach(draw);
  return true;
}

function firstShown(scroller: HTMLElement) {
  if (scroller.scrollTop <= 0) return undefined;
  const { top } = scroller.getBoundingClientRect();
  // Headers outside the grids can stick to the top, wherever the reader is.
  for (const element of scroller.querySelectorAll<HTMLElement>(
    '[data-card-grid] > [data-layout-key]',
  )) {
    const rect = element.getBoundingClientRect();
    if (rect.bottom > top) return { element, offset: rect.top - top };
  }
}

export function settleResize() {
  clearTimeout(timer);
  if (!pendingLayouts.size && !stretches.size) return;
  const anchors = [...stretches.keys()].map(
    (scroller) => [scroller, firstShown(scroller)] as const,
  );
  for (const { styled } of stretches.values())
    for (const element of styled)
      for (const property of [
        'will-change',
        'transform-origin',
        'scale',
        'translate',
      ])
        element.style.removeProperty(property);
  stretches.clear();
  const layouts = [...pendingLayouts];
  pendingLayouts.clear();
  for (const layout of layouts) layout();
  for (const [scroller, anchor] of anchors)
    if (anchor?.element.isConnected)
      scroller.scrollTop +=
        anchor.element.getBoundingClientRect().top -
        scroller.getBoundingClientRect().top -
        anchor.offset;
}

// Long enough for an animation that starts a few frames late to finish.
const deferralMargin = 250;
const deferredLayouts = new Set<() => void>();
let deferral: ReturnType<typeof setTimeout> | undefined;

/** Runs `layout` once the animation about to start is over. */
export function deferLayout(layout: () => void) {
  deferredLayouts.add(layout);
  clearTimeout(deferral);
  deferral = setTimeout(
    settleDeferred,
    getAnimationDuration() + deferralMargin,
  );
}

export function settleDeferred() {
  clearTimeout(deferral);
  const layouts = [...deferredLayouts];
  deferredLayouts.clear();
  for (const layout of layouts) layout();
}

export function forgetLayout(layout: () => void) {
  pendingLayouts.delete(layout);
  deferredLayouts.delete(layout);
}

/** Marks the page while its window changes width, for styles to paint less. */
export function markResizing() {
  let width = innerWidth;
  let ended: ReturnType<typeof setTimeout> | undefined;
  addEventListener('resize', () => {
    // A phone's browser bar changes the height on every scroll.
    if (innerWidth === width) return;
    width = innerWidth;
    document.documentElement.dataset.resizing = '';
    clearTimeout(ended);
    ended = setTimeout(
      () => delete document.documentElement.dataset.resizing,
      settleDelay,
    );
  });
}
