import { getContext, setContext } from 'svelte';
import {
  cancelLayoutAnimations,
  feedTransformPlans,
  hasTransform,
  playAnimations,
  animationsDisabled,
  rectTransform,
  transformKeyframes,
  type AnimationPlan,
  type LayoutRect,
  type PositionSnapshot,
} from './layout-animation';
import {
  captureSidebarMotion,
  captureSidebarResize,
  sidebarResizePlans,
} from './sidebar-motion';
import {
  deferLayout,
  drawLiveLayouts,
  forgetLayout,
  largestStretch,
  queueLiveLayout,
  settleDeferred,
  settleResize,
  type ScaledGrid,
} from './live-resize';
import { pagePreparing } from './page-readiness';
import { compactViewport } from './responsive';

export type CardKind = 'poster' | 'video';

const VIDEO_CARD_WIDTH_PX = 320;
// Poster pages usually fit three cards for every two on video pages. Laying
// posters out two-thirds as wide zooms both alike there, so their text matches.
export const CARD_KINDS: Record<
  CardKind,
  { logicalWidth: number; minColumns: number; maxColumns: number }
> = {
  poster: {
    logicalWidth: (VIDEO_CARD_WIDTH_PX * 2) / 3,
    minColumns: 5,
    maxColumns: 18,
  },
  video: {
    logicalWidth: VIDEO_CARD_WIDTH_PX,
    minColumns: 3,
    maxColumns: 12,
  },
};
export const CARD_GRID_GAP_PX = 12;
export const YOUTUBE_SIDEBAR_LOGICAL_WIDTH_PX = 430;
// Cards lay out at a fixed width and zoom to fill their column, so a 36 px
// channel avatar shows at a size that follows the column count.
export const cardAvatarSizes = (columns: number) =>
  `${((36 / CARD_KINDS.video.logicalWidth) * 100) / columns}vw`;
// `sizes="auto"` resolves to a card's width before its grid's zoom, which says
// nothing about the size it shows at. The column count does.
export const cardImageSizes = (columns: number) => `${100 / columns}vw`;

const gridColumnsKey = Symbol('card grid columns');

export function provideCardGridColumns(columns: () => number) {
  setContext(gridColumnsKey, columns);
}

export function cardGridColumns() {
  return getContext<(() => number) | undefined>(gridColumnsKey);
}

const mediaLayoutSynchronizers = new Set<() => void>();

export function syncMediaLayouts() {
  settleResize();
  for (const synchronize of mediaLayoutSynchronizers) synchronize();
}

export interface CardGridMetrics {
  logicalWidth: number;
  logicalGap: number;
  logicalGridWidth: number;
  scale: number;
  inverseScale: number;
}

export interface YoutubeMediaMetrics extends CardGridMetrics {
  sidebarWidth: number;
}

export function nextCardColumns(
  current: number,
  deltaY: number,
  kind: CardKind,
): number {
  if (deltaY === 0) return current;
  const { minColumns, maxColumns } = CARD_KINDS[kind];
  // A count saved below the range can only step up into it.
  if (deltaY > 0)
    return Math.min(maxColumns, Math.max(minColumns, current + 1));
  return current > minColumns ? current - 1 : current;
}

export function cardGridTemplate(
  columns: number,
  logicalWidth: number,
): string {
  return `repeat(${columns},${logicalWidth}px)`;
}

export function cardGridMetrics(
  availableWidth: number,
  columns: number,
  kind: CardKind,
  gap = CARD_GRID_GAP_PX,
): CardGridMetrics | null {
  const { logicalWidth } = CARD_KINDS[kind];
  const usableWidth = availableWidth - gap * (columns - 1);
  if (usableWidth <= 0) return null;
  const renderedCardWidth = usableWidth / columns;
  const scale = renderedCardWidth / logicalWidth;
  if (scale <= 0) return null;
  const logicalGap = gap / scale;
  const logicalGridWidth = columns * logicalWidth + (columns - 1) * logicalGap;
  return {
    logicalWidth,
    logicalGap,
    logicalGridWidth,
    scale,
    inverseScale: 1 / scale,
  };
}

export function youtubeMediaMetrics(
  availableWidth: number,
  columns: number,
  sidebarOpen: boolean,
  kind: CardKind,
  scrollbarGutter = 0,
  gap = CARD_GRID_GAP_PX,
): YoutubeMediaMetrics | null {
  const { logicalWidth } = CARD_KINDS[kind];
  const fixedWidth = scrollbarGutter + gap * (columns - 1);
  const scopeWidth =
    columns * logicalWidth +
    (sidebarOpen ? YOUTUBE_SIDEBAR_LOGICAL_WIDTH_PX : 0);
  const scalableWidth = availableWidth - fixedWidth;
  if (scalableWidth <= 0 || scopeWidth <= 0) return null;
  const scale = scalableWidth / scopeWidth;
  if (scale <= 0) return null;
  const logicalGap = gap / scale;
  return {
    logicalWidth,
    logicalGap,
    logicalGridWidth: columns * logicalWidth + (columns - 1) * logicalGap,
    scale,
    inverseScale: 1 / scale,
    sidebarWidth: sidebarOpen ? YOUTUBE_SIDEBAR_LOGICAL_WIDTH_PX * scale : 0,
  };
}

function contentWidth(node: HTMLElement): number {
  const style = getComputedStyle(node);
  const left = Number.parseFloat(style.paddingLeft) || 0;
  const right = Number.parseFloat(style.paddingRight) || 0;
  return node.clientWidth - left - right;
}

function feedResizePlans(
  snapshot: PositionSnapshot | null,
  mode: 'scale' | 'width',
): AnimationPlan[] {
  if (!snapshot || animationsDisabled()) return [];
  const { element, rect } = snapshot;
  const final = element.getBoundingClientRect();
  if (final.width <= 0) return [];
  if (mode === 'width') {
    const widthDelta = final.width - rect.width;
    if (Math.abs(widthDelta) < 0.5) return [];
    // Individual cards already animate zoom. Keep the watchlist frame in place.
    return [
      {
        element,
        keyframes: [{ marginRight: `${widthDelta}px` }, { marginRight: '0px' }],
      },
    ];
  }
  const transform = rectTransform(rect, final);
  transform.y = 0;
  transform.scaleY = 1;
  return hasTransform(transform)
    ? feedTransformPlans(element, transform, final)
    : [];
}

type SidebarAnimationMode = 'scale' | 'open' | 'close';

function sidebarScalePlan(
  sidebar: HTMLElement,
  previousRect: LayoutRect | null,
  finalRect: LayoutRect,
  nextScale: number,
  mode: SidebarAnimationMode,
): AnimationPlan | null {
  if (
    !previousRect ||
    finalRect.width <= 0 ||
    finalRect.height <= 0 ||
    nextScale <= 0
  )
    return null;
  const transform = rectTransform(previousRect, finalRect, nextScale);
  const end =
    mode === 'close'
      ? `translateX(${YOUTUBE_SIDEBAR_LOGICAL_WIDTH_PX}px) scale(1, 1)`
      : undefined;
  return { element: sidebar, keyframes: transformKeyframes(transform, end) };
}

function placeCards(
  grid: HTMLElement,
  columns: number,
  metrics: CardGridMetrics,
) {
  grid.style.gridTemplateColumns = cardGridTemplate(
    columns,
    metrics.logicalWidth,
  );
  // Rails place their cards past the visible columns.
  grid.style.gridAutoColumns = `${metrics.logicalWidth}px`;
  grid.style.width = `${metrics.logicalGridWidth}px`;
  grid.style.gap = `${metrics.logicalGap}px`;
}

// Gives the grids their final geometry. A new zoom restyles and lays out every
// card, so `quick` scales them to it instead: only text at its minimum size
// depends on the zoom, and laying it out now would cost as much as the zoom.
// Returns the grids that still have to take their zoom.
function applyGridMetrics(
  grids: HTMLElement[],
  columns: number,
  metrics: CardGridMetrics,
  quick = false,
): ScaledGrid[] {
  const scaled: ScaledGrid[] = [];
  for (const grid of grids) {
    placeCards(grid, columns, metrics);
    grid.style.removeProperty('margin-bottom');
    const ratio = metrics.scale / Number.parseFloat(grid.style.zoom);
    if (
      quick &&
      Math.abs(ratio - 1) > 0.0001 &&
      ratio < largestStretch &&
      ratio > 1 / largestStretch
    ) {
      grid.style.transformOrigin = '0 0';
      grid.style.scale = String(ratio);
      scaled.push({ grid, ratio });
      continue;
    }
    grid.style.removeProperty('will-change');
    grid.style.removeProperty('transform-origin');
    grid.style.removeProperty('scale');
    grid.style.zoom = String(metrics.scale);
    grid.style.setProperty(
      '--media-card-inverse-scale',
      String(metrics.inverseScale),
    );
  }
  return scaled;
}

// Scaling leaves the space a grid takes unchanged.
function fitSpaceBelow(scaled: ScaledGrid[]) {
  const margins = scaled.map(({ grid, ratio }) => {
    const { height, marginBottom } = getComputedStyle(grid);
    return (
      Number.parseFloat(marginBottom) * ratio +
      Number.parseFloat(height) * (ratio - 1)
    );
  });
  scaled.forEach(
    ({ grid }, index) => (grid.style.marginBottom = `${margins[index]}px`),
  );
}

function drawGrids(
  grids: HTMLElement[],
  columns: number,
  metrics: CardGridMetrics,
): ScaledGrid[] {
  return grids.map((grid) => {
    placeCards(grid, columns, metrics);
    const ratio = metrics.scale / Number.parseFloat(grid.style.zoom);
    grid.style.willChange = 'transform';
    grid.style.transformOrigin = '0 0';
    grid.style.scale = String(ratio);
    return { grid, ratio };
  });
}

const gridStyles = [
  'grid-template-columns',
  'grid-auto-columns',
  'width',
  'gap',
  'zoom',
  'scale',
  'will-change',
  'transform-origin',
  'margin-bottom',
  '--media-card-inverse-scale',
];

function clearGridMetrics(grids: HTMLElement[]) {
  for (const grid of grids)
    for (const property of gridStyles) grid.style.removeProperty(property);
}

// Compact cards size their text against the zoom. A page out of sight takes its
// zoom now, as taking it later would cut its entry animation short.
const quickLayouts = () =>
  !animationsDisabled() && !compactViewport.current && !pagePreparing();

// One observer for every scope: their layouts are then drawn together.
const resizes = new Map<Element, (entry: ResizeObserverEntry) => void>();
let resizeObserver: ResizeObserver | undefined;

function observeResize(
  node: HTMLElement,
  resize: (entry: ResizeObserverEntry) => void,
) {
  resizeObserver ??= new ResizeObserver((entries) => {
    for (const entry of entries) resizes.get(entry.target)?.(entry);
    drawLiveLayouts();
  });
  resizes.set(node, resize);
  resizeObserver.observe(node);
  return () => {
    resizes.delete(node);
    resizeObserver?.unobserve(node);
  };
}

export interface CardScaleOptions {
  kind: CardKind;
  columns: number;
}

export function scaleCardScope(node: HTMLElement, initial: CardScaleOptions) {
  // The sidebar's scope sizes these grids together with its sidebar.
  if (node.closest('[data-sidebar-media-scope]')) return;
  let options = initial;
  let lastWidth: number | null = null;
  let observedWidth = 0;
  let grids: HTMLElement[] = [];

  function apply(quick = false) {
    const width = contentWidth(node);
    const metrics = cardGridMetrics(width, options.columns, options.kind);
    if (!metrics) return;
    cancelLayoutAnimations(grids);
    lastWidth = width;
    const scaled = applyGridMetrics(grids, options.columns, metrics, quick);
    fitSpaceBelow(scaled);
    if (scaled.length) deferLayout(settle);
  }

  const settle = () => apply();

  const unchanged = () =>
    lastWidth !== null && Math.abs(observedWidth - lastWidth) < 0.5;

  function resize() {
    if (unchanged()) return;
    settleDeferred();
    if (unchanged()) return;
    const metrics = cardGridMetrics(
      observedWidth,
      options.columns,
      options.kind,
    );
    if (!metrics) return;
    // Nothing has been laid out yet.
    if (lastWidth === null) return settle();
    lastWidth = observedWidth;
    queueLiveLayout({
      parts: grids.map((element) => ({ element, scale: metrics.scale })),
      draw: () => drawGrids(grids, options.columns, metrics),
      settle,
    });
  }

  function refreshGrids() {
    grids = [...node.querySelectorAll<HTMLElement>('[data-card-grid]')];
    apply();
  }

  function containsCardGrid(target: Node): boolean {
    return (
      target instanceof HTMLElement &&
      (target.hasAttribute('data-card-grid') ||
        target.querySelector('[data-card-grid]') !== null)
    );
  }

  const synchronize = () => apply(quickLayouts());

  // Reading the width here would lay the page out again for every scope on it.
  const stopObserving = observeResize(node, (entry) => {
    observedWidth = entry.contentRect.width;
    resize();
  });
  const mutationObserver = new MutationObserver((records) => {
    if (
      records.some(
        (record) =>
          [...record.addedNodes].some(containsCardGrid) ||
          [...record.removedNodes].some(containsCardGrid),
      )
    ) {
      refreshGrids();
    }
  });
  mutationObserver.observe(node, { childList: true, subtree: true });
  mediaLayoutSynchronizers.add(synchronize);
  refreshGrids();

  return {
    update(next: CardScaleOptions) {
      if (next.columns === options.columns && next.kind === options.kind)
        return;
      settleResize();
      options = next;
      apply(quickLayouts());
    },
    destroy() {
      stopObserving();
      mutationObserver.disconnect();
      mediaLayoutSynchronizers.delete(synchronize);
      forgetLayout(settle);
      cancelLayoutAnimations(grids);
      clearGridMetrics(grids);
    },
  };
}

export interface YoutubeScaleOptions extends CardScaleOptions {
  sidebarOpen: boolean;
}

export function scaleYoutubeMediaScope(
  node: HTMLElement,
  initial: YoutubeScaleOptions,
) {
  let options = initial;
  let lastWidth: number | null = null;
  let lastHeight: number | null = null;
  let grids: HTMLElement[] = [];
  let headers: HTMLElement[] = [];
  let feed: HTMLElement | null = null;
  let sidebarFrame: HTMLElement | null = null;
  let sidebarScale: HTMLElement | null = null;
  let sidebarAnimationGeneration = 0;

  function refreshTargets() {
    grids = [...node.querySelectorAll<HTMLElement>('[data-card-grid]')];
    headers = [
      ...node.querySelectorAll<HTMLElement>('[data-card-group-header]'),
    ];
    feed = node.querySelector<HTMLElement>('[data-feed-content]');
    sidebarFrame = node.querySelector<HTMLElement>(
      '[data-youtube-watchlist-frame]',
    );
    sidebarScale = node.querySelector<HTMLElement>(
      '[data-youtube-watchlist-scale]',
    );
  }

  // The feed's scrollbar and padding, which the cards don't scale into.
  function feedInset() {
    return feed ? Math.max(0, feed.offsetWidth - contentWidth(feed)) : 0;
  }

  function apply(
    width: number,
    height: number,
    gutter: number,
    animateGrid = false,
    sidebarAnimation: SidebarAnimationMode | null = null,
    quick = false,
  ) {
    const metrics = youtubeMediaMetrics(
      width,
      options.columns,
      options.sidebarOpen,
      options.kind,
      gutter,
    );
    if (!metrics) return;
    const motionEnabled = !animationsDisabled();
    const feedSnapshot =
      motionEnabled && !animateGrid && sidebarAnimation === 'scale' && feed
        ? { element: feed, rect: feed.getBoundingClientRect() }
        : null;
    const sidebarWasHidden = sidebarScale
      ? getComputedStyle(sidebarScale).visibility === 'hidden'
      : false;
    const previousSidebarRect =
      sidebarAnimation && sidebarScale && !sidebarWasHidden && motionEnabled
        ? sidebarScale.getBoundingClientRect()
        : null;
    const animateSidebar =
      animateGrid && sidebarScale
        ? captureSidebarMotion(node, {
            element: sidebarScale,
            enter: sidebarAnimation === 'open' && sidebarWasHidden,
            exit: sidebarAnimation === 'close',
          })
        : undefined;
    const sidebarContent = animateSidebar
      ? []
      : captureSidebarResize(
          sidebarScale,
          Boolean(sidebarAnimation && !sidebarWasHidden && motionEnabled),
        );
    const feedContent =
      animateGrid && !animateSidebar
        ? captureSidebarResize(node, motionEnabled).filter(
            (snapshot) =>
              !snapshot.element.closest('[data-youtube-watchlist-frame]'),
          )
        : [];
    cancelLayoutAnimations([
      ...grids,
      ...headers,
      ...(feed ? [feed] : []),
      ...(sidebarScale ? [sidebarScale] : []),
    ]);
    lastWidth = width;
    lastHeight = height;
    const scaled = applyGridMetrics(grids, options.columns, metrics, quick);
    fitSpaceBelow(scaled);
    if (scaled.length) deferLayout(settled);

    if (sidebarFrame) {
      sidebarFrame.style.width = `${metrics.sidebarWidth}px`;
      sidebarFrame.style.height = `${height}px`;
    }
    if (sidebarScale) {
      sidebarScale.style.visibility =
        options.sidebarOpen ||
        sidebarAnimation === 'close' ||
        sidebarScale.hasAttribute('data-sidebar-exit')
          ? 'visible'
          : 'hidden';
      sidebarScale.style.width = `${YOUTUBE_SIDEBAR_LOGICAL_WIDTH_PX}px`;
      sidebarScale.style.height = `${height / metrics.scale}px`;
      sidebarScale.style.zoom = String(metrics.scale);
      sidebarScale.style.removeProperty('scale');
      sidebarScale.style.transform = 'none';
      sidebarScale.style.transformOrigin = 'top left';
      sidebarScale.style.setProperty(
        '--youtube-media-scale',
        String(metrics.scale),
      );
      sidebarScale.style.setProperty(
        '--media-card-inverse-scale',
        String(metrics.inverseScale),
      );
    }

    const plans = [
      ...feedResizePlans(feedSnapshot, 'width'),
      ...sidebarResizePlans(feedContent),
      ...sidebarResizePlans(sidebarContent),
    ];
    let sidebarPlan: AnimationPlan | null = null;
    if (!animateSidebar && sidebarAnimation && sidebarScale && motionEnabled) {
      const finalRect = sidebarScale.getBoundingClientRect();
      const startRect =
        sidebarAnimation === 'open' && sidebarWasHidden
          ? new DOMRect(
              finalRect.left + finalRect.width,
              finalRect.top,
              finalRect.width,
              finalRect.height,
            )
          : previousSidebarRect;
      sidebarPlan = sidebarScalePlan(
        sidebarScale,
        startRect,
        finalRect,
        metrics.scale,
        sidebarAnimation,
      );
      if (sidebarPlan) plans.push(sidebarPlan);
    }
    const generation = ++sidebarAnimationGeneration;
    const animations = animateSidebar
      ? animateSidebar()
      : playAnimations(plans);
    if (sidebarAnimation === 'close' && sidebarScale) {
      const hide = () => {
        if (
          generation === sidebarAnimationGeneration &&
          !options.sidebarOpen &&
          sidebarScale
        ) {
          sidebarScale.style.visibility = 'hidden';
        }
      };
      const animation = animateSidebar
        ? animations.find(
            (animation) =>
              animation.effect instanceof KeyframeEffect &&
              animation.effect.target === sidebarScale,
          )
        : sidebarPlan
          ? animations[plans.indexOf(sidebarPlan)]
          : undefined;
      if (animation) void animation.finished.then(hide, () => undefined);
      else hide();
    }
  }

  const settle = (quick = false) =>
    apply(node.clientWidth, node.clientHeight, feedInset(), false, null, quick);
  const settled = () => settle();
  const synchronize = () => settle(quickLayouts());

  function unchanged(width: number, height: number) {
    return (
      lastWidth !== null &&
      Math.abs(width - lastWidth) < 0.5 &&
      // Height only sizes the watchlist sidebar. Without it (mobile), the
      // pinned player's reveal must not re-apply the layout every frame.
      (sidebarFrame === null ||
        (lastHeight !== null && Math.abs(height - lastHeight) < 0.5))
    );
  }

  function resize() {
    const width = node.clientWidth;
    const height = node.clientHeight;
    if (unchanged(width, height)) return;
    settleDeferred();
    if (unchanged(width, height)) return;
    const metrics = youtubeMediaMetrics(
      width,
      options.columns,
      options.sidebarOpen,
      options.kind,
      feedInset(),
    );
    if (!metrics) return;
    // Nothing has been laid out yet.
    if (lastWidth === null) return settle();
    const widthChanged = Math.abs(width - lastWidth) >= 0.5;
    lastHeight = height;
    const drawSidebar = () => {
      if (sidebarFrame) {
        sidebarFrame.style.width = `${metrics.sidebarWidth}px`;
        sidebarFrame.style.height = `${height}px`;
      }
      if (sidebarScale)
        sidebarScale.style.height = `${height / metrics.scale}px`;
    };
    if (!widthChanged) return drawSidebar();
    lastWidth = width;
    const parts = [...grids];
    if (sidebarScale && options.sidebarOpen) parts.push(sidebarScale);
    queueLiveLayout({
      parts: parts.map((element) => ({ element, scale: metrics.scale })),
      draw() {
        drawSidebar();
        if (sidebarScale) {
          // Its box keeps its old width until the resize settles, against the
          // frame's right edge.
          sidebarScale.style.transformOrigin = 'top right';
          sidebarScale.style.scale = String(
            metrics.scale / Number.parseFloat(sidebarScale.style.zoom),
          );
        }
        return drawGrids(grids, options.columns, metrics);
      },
      settle: settled,
    });
  }

  function containsTarget(target: Node) {
    return (
      target instanceof HTMLElement &&
      (target.hasAttribute('data-card-grid') ||
        target.hasAttribute('data-card-group-header') ||
        target.hasAttribute('data-feed-content') ||
        target.hasAttribute('data-youtube-watchlist-frame') ||
        target.querySelector(
          '[data-card-grid], [data-card-group-header], [data-feed-content], [data-youtube-watchlist-frame]',
        ) !== null)
    );
  }

  const stopObserving = observeResize(node, resize);
  const mutationObserver = new MutationObserver((records) => {
    if (
      records.some(
        (record) =>
          [...record.addedNodes].some(containsTarget) ||
          [...record.removedNodes].some(containsTarget),
      )
    ) {
      refreshTargets();
      settle();
    }
  });
  mutationObserver.observe(node, { childList: true, subtree: true });
  mediaLayoutSynchronizers.add(synchronize);
  refreshTargets();
  settle();

  return {
    update(next: YoutubeScaleOptions) {
      const sidebarChanged = next.sidebarOpen !== options.sidebarOpen;
      const columnsChanged =
        next.columns !== options.columns || next.kind !== options.kind;
      if (!sidebarChanged && !columnsChanged) return;
      const sidebarAnimation: SidebarAnimationMode | null = sidebarChanged
        ? next.sidebarOpen
          ? 'open'
          : 'close'
        : columnsChanged && next.sidebarOpen
          ? 'scale'
          : null;
      settleResize();
      options = next;
      const width = node.clientWidth;
      const height = node.clientHeight;
      const gutter = feedInset();
      apply(
        width,
        height,
        gutter,
        sidebarChanged && !columnsChanged,
        sidebarAnimation,
        quickLayouts(),
      );
    },
    destroy() {
      stopObserving();
      mutationObserver.disconnect();
      mediaLayoutSynchronizers.delete(synchronize);
      forgetLayout(settled);
      sidebarAnimationGeneration += 1;
      captureSidebarResize(sidebarScale, false);
      cancelLayoutAnimations([
        ...grids,
        ...headers,
        ...(feed ? [feed] : []),
        ...(sidebarScale ? [sidebarScale] : []),
      ]);
      clearGridMetrics(grids);
      sidebarFrame?.style.removeProperty('width');
      sidebarFrame?.style.removeProperty('height');
      if (sidebarScale) {
        sidebarScale.style.removeProperty('width');
        sidebarScale.style.removeProperty('height');
        sidebarScale.style.removeProperty('zoom');
        sidebarScale.style.removeProperty('scale');
        sidebarScale.style.removeProperty('transform');
        sidebarScale.style.removeProperty('transform-origin');
        sidebarScale.style.removeProperty('visibility');
        sidebarScale.style.removeProperty('--youtube-media-scale');
        sidebarScale.style.removeProperty('--media-card-inverse-scale');
      }
    },
  };
}
