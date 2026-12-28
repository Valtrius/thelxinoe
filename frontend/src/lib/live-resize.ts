import { getAnimationDuration } from './motion';
import { compactViewport } from './responsive';

// Laying out every card again for each frame of a window resize costs many
// times the frame. Until the size holds still, grids and the list sidebar keep
// the zoom they are laid out at and are scaled as composited layers. Gaps and
// the text at its minimum size don't follow the zoom, so those are laid out as
// the size changes.

const settleDelay = 150;
// Past this, stretched artwork looks soft and rows go missing at the bottom.
export const largestStretch = 1.5;

// WebKit never lays text out below 9 px, so text at its minimum can only shrink
// with its part. A part that grows is laid out again with this much to spare.
const spareZoom = 1.25;
const largestGrowth = 1.03;

// WebKit takes milliseconds to load a font at a size it has not shown yet, so
// nearby scales share one.
const scaleStep = Math.log(1.02);
// Text this far from its size does not wait for its part's turn.
const largestTextError = 0.1;

export interface ScaledGrid {
  grid: HTMLElement;
  ratio: number;
}

/** A grid or a list sidebar, and the scale it has to show at. */
interface LivePart {
  element: HTMLElement;
  scale: number;
}

export interface LiveLayout {
  parts: LivePart[];
  /** Writes the geometry of the new size, without reading the page. */
  draw: () => ScaledGrid[];
  /** Lays everything out once the size holds still. */
  settle: () => void;
}

interface Place {
  card: HTMLElement;
  /** The part of the card above the top of its scroller. */
  hidden: number;
  scrollTop: number;
}

interface LiveText {
  /** The scale it is laid out for. */
  scale: number;
  /** Its size when above the minimum, once it has shown at it. */
  size?: number;
}

const inverseScale = '--media-card-inverse-scale';
const cardText = '[class*="card-text-"]';
const compactCardText = '[class*="card-pixels"]';
const sidebarText = `${cardText}, [class*="${inverseScale}"]`;
// As `card-text` has it.
const smallestText = 9;

let queue: LiveLayout[] = [];
const pendingLayouts = new Set<() => void>();
const places = new Map<HTMLElement, Place | undefined>();
const followers = new Map<HTMLElement, HTMLElement[]>();
/** The scale that the text of a part is laid out for, unless it has its own. */
const textScales = new Map<HTMLElement, number>();
const liveTexts = new Map<HTMLElement, LiveText>();
let timer: ReturnType<typeof setTimeout> | undefined;
let catchingUp = 0;

const sharedScale = (scale: number) =>
  Math.exp(Math.round(Math.log(scale) / scaleStep) * scaleStep);
const zoomOf = ({ element }: LivePart) => Number.parseFloat(element.style.zoom);

function placeIn(scroller: HTMLElement): Place | undefined {
  if (scroller.scrollTop <= 0) return undefined;
  const { top } = scroller.getBoundingClientRect();
  // Headers outside the grids can stick to the top, wherever the reader is.
  for (const card of scroller.querySelectorAll<HTMLElement>(
    '[data-card-grid] > [data-layout-key]',
  )) {
    const rect = card.getBoundingClientRect();
    if (rect.bottom > top)
      return {
        card,
        hidden: (top - rect.top) / rect.height,
        scrollTop: scroller.scrollTop,
      };
  }
}

function findPlaces(parts: LivePart[]) {
  for (const { element } of parts) {
    const scroller = element.closest<HTMLElement>('[data-feed-scroll]');
    if (!scroller) continue;
    // The reader can scroll during the resize.
    if ((places.get(scroller)?.scrollTop ?? 0) !== scroller.scrollTop)
      places.set(scroller, placeIn(scroller));
  }
}

function keepPlaces() {
  for (const [scroller, place] of places) {
    if (!place?.card.isConnected) continue;
    const { top } = scroller.getBoundingClientRect();
    const rect = place.card.getBoundingClientRect();
    scroller.scrollTop += rect.top + place.hidden * rect.height - top;
    place.scrollTop = scroller.scrollTop;
  }
}

function shownText({ element }: LivePart): HTMLElement[] {
  if (!element.hasAttribute('data-card-grid'))
    return [...element.querySelectorAll<HTMLElement>(sidebarText)];
  const selector = compactViewport.current ? compactCardText : cardText;
  // Cards about to show, as the window can change a lot in a frame.
  const margin = innerHeight / 4;
  return [...element.children].flatMap((card) => {
    if (card.hasAttribute('data-offscreen')) return [];
    // Cards past the end of a rail can still set its height.
    const { top, bottom } = card.getBoundingClientRect();
    return bottom < -margin || top > innerHeight + margin
      ? []
      : [...card.querySelectorAll<HTMLElement>(selector)];
  });
}

/** The text of a part that has to show at another size, and by how much. */
function outdatedText(part: LivePart) {
  const partScale = textScales.get(part.element) ?? zoomOf(part);
  const scale = sharedScale(part.scale);
  let error = 0;
  const texts = shownText(part).filter((element) => {
    let text = liveTexts.get(element);
    if (!text) {
      text = {
        scale: partScale,
        size: element.matches(cardText) ? undefined : 0,
      };
      liveTexts.set(element, text);
    }
    if (text.size === undefined) {
      const size = Number.parseFloat(getComputedStyle(element).fontSize);
      if (size > (smallestText / text.scale) * 1.001) text.size = size;
    }
    const sizeAt = (at: number) => Math.max(text.size ?? 0, smallestText / at);
    const own = Math.abs(sizeAt(scale) / sizeAt(text.scale) - 1);
    error = Math.max(error, own);
    return own > 0.001;
  });
  return { texts, scale, error };
}

// New text sizes make WebKit paint their whole part again, so parts take turns.
// Returns whether some have to wait for another frame.
function resizeText(parts: LivePart[]): boolean {
  const outdated = parts
    .map(outdatedText)
    .filter(({ texts }) => texts.length)
    .sort((a, b) => b.error - a.error);
  const resized = outdated.filter(
    ({ error }, index) => index === 0 || error > largestTextError,
  );
  for (const { texts, scale } of resized)
    for (const element of texts) {
      liveTexts.get(element)!.scale = scale;
      element.style.setProperty(inverseScale, String(1 / scale));
    }
  return resized.length < outdated.length;
}

// Laying a part out can take more than a frame, so parts take turns here too.
// Returns whether some have to wait for another frame.
function relayParts(parts: LivePart[]): boolean {
  let turn = true;
  let waiting = false;
  for (const part of parts) {
    const ratio = part.scale / zoomOf(part);
    const far = ratio > largestStretch || ratio < 1 / largestStretch;
    if (!far && ratio <= largestGrowth) continue;
    if (!far && !turn) {
      waiting = true;
      continue;
    }
    turn = false;
    const { element } = part;
    const scale = sharedScale(part.scale);
    element.style.zoom = String(part.scale * (ratio > 1 ? spareZoom : 1));
    element.style.setProperty(inverseScale, String(1 / scale));
    textScales.set(element, scale);
    for (const node of liveTexts.keys())
      if (element.contains(node)) {
        node.style.removeProperty(inverseScale);
        liveTexts.delete(node);
      }
  }
  return waiting;
}

function followersOf(grid: HTMLElement) {
  const scroller = grid.closest('[data-feed-scroll]');
  const found: HTMLElement[] = [];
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
      if (next instanceof HTMLElement) found.push(next);
  return found;
}

// Scaling leaves the space a grid takes unchanged. Moving what follows it by
// laying the page out would make WebKit paint all of it again.
function moveFollowers(scaled: ScaledGrid[]) {
  const shifts = new Map<HTMLElement, number>();
  const spaces = scaled.map(({ grid, ratio }) => {
    const { height, marginBottom } = getComputedStyle(grid);
    return (
      (Number.parseFloat(height) + Number.parseFloat(marginBottom)) *
      Number.parseFloat(grid.style.zoom) *
      (ratio - 1)
    );
  });
  scaled.forEach(({ grid }, index) => {
    let below = followers.get(grid);
    if (!below) followers.set(grid, (below = followersOf(grid)));
    for (const follower of below)
      shifts.set(follower, (shifts.get(follower) ?? 0) + spaces[index]);
  });
  for (const [follower, shift] of shifts) {
    follower.style.willChange = 'transform';
    follower.style.translate = `0 ${shift}px`;
  }
}

/** Shows `layout` with the others of this frame, in `drawLiveLayouts`. */
export function queueLiveLayout(layout: LiveLayout) {
  queue.push(layout);
}

export function drawLiveLayouts() {
  if (!queue.length) return;
  const layouts = queue;
  queue = [];
  clearTimeout(timer);
  timer = setTimeout(settleResize, settleDelay);
  for (const { settle } of layouts) pendingLayouts.add(settle);
  draw(layouts);
}

// Reads come before the writes that would make them lay the page out again.
function draw(layouts: LiveLayout[]) {
  cancelAnimationFrame(catchingUp);
  const parts = layouts.flatMap((layout) => layout.parts);
  findPlaces(parts);
  const textWaiting = resizeText(parts);
  const partsWaiting = relayParts(parts);
  moveFollowers(layouts.flatMap((layout) => layout.draw()));
  keepPlaces();
  if (textWaiting || partsWaiting)
    catchingUp = requestAnimationFrame(() => draw(layouts));
}

export function settleResize() {
  clearTimeout(timer);
  cancelAnimationFrame(catchingUp);
  if (!pendingLayouts.size) return;
  for (const text of liveTexts.keys()) text.style.removeProperty(inverseScale);
  liveTexts.clear();
  textScales.clear();
  for (const follower of new Set([...followers.values()].flat())) {
    follower.style.removeProperty('will-change');
    follower.style.removeProperty('translate');
  }
  followers.clear();
  const layouts = [...pendingLayouts];
  pendingLayouts.clear();
  for (const layout of layouts) layout();
  keepPlaces();
  places.clear();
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
