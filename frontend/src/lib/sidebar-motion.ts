import {
  cancelLayoutAnimations,
  cardGridScale,
  hasTransform,
  isVisible,
  mediaZoom,
  playAnimations,
  animationsDisabled,
  rectTransform,
  transformKeyframes,
  type AnimationPlan,
  type LayoutRect,
  type LayoutTransform,
  type PositionSnapshot,
} from './layout-animation';
import { settleResize } from './live-resize';

interface SidebarOrigin extends PositionSnapshot {
  mode: string;
}

interface SidebarSnapshot extends SidebarOrigin {
  origin?: SidebarOrigin;
  mediaScale?: number;
  mediaGap?: number;
  mediaHeight?: number;
  enter?: boolean;
  exit?: boolean;
}

type WatchlistChange = { element: HTMLElement; enter: boolean; exit: boolean };
const shellMotions = new WeakMap<
  HTMLElement,
  {
    capture: (
      root: HTMLElement,
      main: HTMLElement | null,
      watchlist?: WatchlistChange,
    ) => () => Animation[];
  }
>();

export function captureSidebarMotion(
  node: HTMLElement,
  watchlist?: WatchlistChange,
) {
  const shell = node.closest<HTMLElement>('[data-sidebar-shell]');
  return shell
    ? shellMotions.get(shell)?.capture(shell, node.closest('main'), watchlist)
    : undefined;
}

const positionX = new Set([
  'x',
  'xy',
  'x-pos',
  'xy-pos',
  'rail',
  'viewport',
  'video',
  'media',
]);
const positionY = new Set([
  'y',
  'xy',
  'y-pos',
  'xy-pos',
  'rail',
  'viewport',
  'video',
  'media',
]);

function visualRect(element: HTMLElement, mode: string): LayoutRect {
  const rect = element.getBoundingClientRect();
  if (mode !== 'viewport') return rect;
  const inset = getComputedStyle(element).clipPath.match(
    /^inset\(0px (-?[\d.]+)px 0px 0px\)$/,
  );
  if (!inset) return rect;
  const width = rect.width - Number(inset[1]);
  return {
    ...rect.toJSON(),
    left: rect.left,
    top: rect.top,
    right: rect.left + width,
    bottom: rect.bottom,
    width,
    height: rect.height,
  };
}

// Inside a page, elements that show an edge or some text find their own mode.
const pages = new Set<HTMLElement>();

export function sidebarLayout(node: HTMLElement) {
  pages.add(node);
  return { destroy: () => pages.delete(node) };
}

const positioned =
  'h1, h2, h3, h4, p, label, form, button, a, svg, strong, small, dt, dd, .inline-flex, .panel > :not(header, fieldset), .row > :not(header, fieldset), .statistics article > :not(header, fieldset), span.ml-auto, span.flex, span.block, .flex > span, .grid > span';
// A stretched frame shows no distortion, and what it holds counters it.
const framed =
  '.panel, .row, .statistics article, [data-sidebar-panel], [role="dialog"], input:not([type=checkbox], [type=radio]), select, textarea, img, table, th, td, .border:not(button, a), .border-t:not(button, a), .border-b:not(button, a), .settings-section';
const ownLayout =
  '[data-card-grid], [data-sidebar-group], [data-youtube-watchlist-scale], .media-tile, .settings-navigation, [role="grid"]';

function resizeModes(root: HTMLElement) {
  const modes = new Map<HTMLElement, string>();
  const containing = [...pages].filter(
    (page) => page.contains(root) || root.contains(page),
  );
  for (const element of root.querySelectorAll<HTMLElement>(
    `[data-sidebar-resize], ${positioned}, ${framed}`,
  )) {
    if (element.parentElement?.closest('[data-sidebar-group]')) continue;
    const mode = element.dataset.sidebarResize;
    if (mode) {
      modes.set(element, mode);
      continue;
    }
    if (
      element.closest(ownLayout) ||
      element.parentElement?.closest('svg') ||
      !containing.some((page) => page.contains(element))
    )
      continue;
    const isFramed = element.matches(framed);
    const { display, scale, rotate } = getComputedStyle(element);
    // The animation's origin would move what these do to the element.
    if (scale !== 'none' || rotate !== 'none') continue;
    // Neither has a box to transform.
    if (
      !element.matches('svg, img') &&
      (display === 'inline' || display === 'contents')
    )
      continue;
    modes.set(element, isFramed ? 'xy' : 'xy-pos');
  }
  return modes;
}

export function captureSidebarResize(
  root: HTMLElement | null,
  enabled = true,
): SidebarSnapshot[] {
  if (!root) return [];
  const modes = resizeModes(root);
  const elements = [...modes.keys()];
  const origins = new Map<HTMLElement, SidebarOrigin>();
  const snapshots = enabled
    ? elements.map((element) => {
        const mode = modes.get(element)!;
        // Local grid/watchlist zooms must not counter a surrounding viewport
        // that is outside this animation and is not moving with them.
        let originElement = element.parentElement;
        while (originElement && !modes.has(originElement))
          originElement = originElement.parentElement;
        if (originElement && !origins.has(originElement)) {
          const mode = modes.get(originElement)!;
          origins.set(originElement, {
            element: originElement,
            rect: visualRect(originElement, mode),
            mode,
          });
        }
        const first =
          mode === 'media'
            ? (element.firstElementChild as HTMLElement | null)
            : null;
        const second = first?.nextElementSibling;
        const firstRect = first?.getBoundingClientRect();
        return {
          element,
          mode,
          rect: visualRect(element, mode),
          origin: originElement ? origins.get(originElement) : undefined,
          mediaScale:
            first && firstRect
              ? firstRect.width / first.offsetWidth
              : undefined,
          mediaGap:
            second && firstRect
              ? second.getBoundingClientRect().left - firstRect.right
              : undefined,
          mediaHeight: firstRect?.height,
          exit: element.hasAttribute('data-sidebar-exit'),
        };
      })
    : [];
  cancelLayoutAnimations(elements);
  return snapshots;
}

export function sidebarResizeTransform(
  previous: LayoutRect,
  final: LayoutRect,
  mode: string,
  zoom: number,
): LayoutTransform {
  const transform = rectTransform(previous, final, zoom);
  if (!positionX.has(mode)) transform.x = 0;
  if (!positionY.has(mode)) transform.y = 0;
  if (!['x', 'xy'].includes(mode)) transform.scaleX = 1;
  if (!['y', 'xy'].includes(mode)) transform.scaleY = 1;
  return transform;
}

// Cards resize together; the screen-space gaps remain constant. Each later
// column is shifted with a transform instead of animating column-gap, so the
// grid and its cards stay on the compositor without per-frame layout.
function mediaGapPlans(
  grid: HTMLElement,
  final: LayoutRect,
  worldFrames: LayoutTransform[],
  zoom: number,
  previousGap: number,
  viewport: LayoutRect,
): AnimationPlan[] {
  const finalGap = (Number.parseFloat(grid.style.gap) || 0) * zoom;
  const last = worldFrames.length - 1;
  // Per-column shift in the cards' own zoomed and scaled coordinate space.
  const shifts = worldFrames.map(({ scaleX }, index) => {
    const gap = finalGap + (previousGap - finalGap) * (1 - index / last);
    return (gap / scaleX - finalGap) / zoom;
  });
  const largest = Math.max(
    ...shifts.map(
      (shift, index) => Math.abs(shift) * zoom * worldFrames[index].scaleX,
    ),
  );
  const start = worldFrames[0];
  const plans: AnimationPlan[] = [];
  for (const card of grid.children) {
    if (!(card instanceof HTMLElement)) continue;
    const bounds = card.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0) continue;
    const top = final.top + start.y + (bounds.top - final.top) * start.scaleY;
    // Cards follow row order, so nothing after this row can become visible.
    if (Math.min(bounds.top, top) > viewport.bottom + 240) break;
    const column = Math.round(
      (bounds.left - final.left) / (bounds.width + finalGap),
    );
    if (column < 1 || column * largest < 0.5) continue;
    const left =
      final.left +
      start.x +
      column * (bounds.width * start.scaleX + previousGap);
    const width = bounds.width * start.scaleX;
    const height = bounds.height * start.scaleY;
    const startBounds = {
      left,
      top,
      right: left + width,
      bottom: top + height,
      width,
      height,
    };
    if (
      !isVisible(bounds, viewport, 240) &&
      !isVisible(startBounds, viewport, 240)
    )
      continue;
    plans.push({
      element: card,
      owner: grid,
      keyframes: shifts.map((shift, index) => ({
        transform: `translate(${column * shift}px, 0px)`,
        offset: index / last,
      })),
    });
  }
  return plans;
}

export function sidebarResizePlans(
  snapshots: SidebarSnapshot[],
): AnimationPlan[] {
  if (animationsDisabled()) return [];
  const finals = new Map(
    snapshots.map((snapshot) => [
      snapshot.element,
      snapshot.element.getBoundingClientRect(),
    ]),
  );
  const mediaHeights = new Map(
    snapshots
      .filter((snapshot) => snapshot.mode === 'media')
      .map(({ element }) => [
        element,
        element.firstElementChild?.getBoundingClientRect().height,
      ]),
  );
  const zooms = new Map<Element, number>();
  const plans: AnimationPlan[] = [];
  const viewport = {
    top: 0,
    left: 0,
    right: innerWidth,
    bottom: innerHeight,
    width: innerWidth,
    height: innerHeight,
  };
  const worlds = new Map<HTMLElement, LayoutTransform[]>();
  const identity = { x: 0, y: 0, scaleX: 1, scaleY: 1 };
  const samples = 24;
  for (const snapshot of snapshots) {
    const {
      element,
      mode,
      origin,
      mediaScale,
      mediaGap,
      mediaHeight,
      enter,
      exit,
    } = snapshot;
    const final = finals.get(element)!;
    if (final.width <= 0 || final.height <= 0) continue;
    const rect = enter
      ? new DOMRect(
          final.left + final.width,
          final.top,
          final.width,
          final.height,
        )
      : snapshot.rect;
    if (!isVisible(rect, viewport, 240) && !isVisible(final, viewport, 240))
      continue;
    let zoom = 1;
    if (mode === 'media') {
      zoom = cardGridScale(element);
    } else if (element.hasAttribute('data-sidebar-resize-zoom')) {
      const owner =
        element.closest('[data-youtube-watchlist-scale]') ?? element;
      if (!zooms.has(owner)) zooms.set(owner, mediaZoom(owner));
      zoom = zooms.get(owner)!;
    }
    const transform = sidebarResizeTransform(rect, final, mode, 1);
    if (mode === 'media' && mediaScale) {
      transform.scaleX = mediaScale / zoom;
      transform.scaleY =
        mediaHeight && mediaHeights.get(element)
          ? mediaHeight / mediaHeights.get(element)!
          : rect.height / final.height;
    }
    if (mode === 'video') {
      const video = element as HTMLVideoElement;
      const aspect =
        video.videoWidth / video.videoHeight || final.width / final.height;
      const scale =
        Math.min(rect.width / aspect, rect.height) /
        Math.min(final.width / aspect, final.height);
      transform.x =
        rect.left +
        rect.width / 2 -
        (final.left + final.width / 2) +
        (final.width * (1 - scale)) / 2;
      transform.y =
        rect.top +
        rect.height / 2 -
        (final.top + final.height / 2) +
        (final.height * (1 - scale)) / 2;
      transform.scaleX = scale;
      transform.scaleY = scale;
    }
    const parentFrames = origin ? worlds.get(origin.element) : undefined;
    const parentRect = origin ? finals.get(origin.element) : undefined;
    const worldFrames: LayoutTransform[] = [];
    let changed = false;
    const relatives = Array.from({ length: samples + 1 }, (_, index) => {
      const offset = index / samples;
      const remaining = 1 - offset;
      const parent = parentFrames?.[index] ?? identity;
      const inheritedX = parentRect
        ? parent.x + (final.left - parentRect.left) * (parent.scaleX - 1)
        : 0;
      const inheritedY = parentRect
        ? parent.y + (final.top - parentRect.top) * (parent.scaleY - 1)
        : 0;
      const controlsX = positionX.has(mode);
      const controlsY = positionY.has(mode);
      const world = {
        x: controlsX
          ? transform.x * remaining + (exit ? final.width * offset : 0)
          : inheritedX,
        y: controlsY ? transform.y * remaining : inheritedY,
        scaleX: controlsX
          ? 1 + (transform.scaleX - 1) * remaining
          : parent.scaleX,
        scaleY: controlsY
          ? 1 + (transform.scaleY - 1) * remaining
          : parent.scaleY,
      };
      worldFrames.push(world);
      const relative = {
        x: controlsX ? (world.x - inheritedX) / (parent.scaleX * zoom) : 0,
        y: controlsY ? (world.y - inheritedY) / (parent.scaleY * zoom) : 0,
        scaleX: controlsX ? world.scaleX / parent.scaleX : 1,
        scaleY: controlsY ? world.scaleY / parent.scaleY : 1,
      };
      changed ||=
        hasTransform(relative) ||
        Math.abs(relative.scaleX - 1) * final.width >= 0.5 ||
        Math.abs(relative.scaleY - 1) * final.height >= 0.5;
      return relative;
    });
    worlds.set(element, worldFrames);
    // Cards past the new edge stay until they have slid out of the window.
    const cut = rect.width - final.width;
    if (mode === 'rail' && cut >= 0.5) {
      const frame = { marginRight: `${-cut}px` };
      plans.push({ element, keyframes: [frame, frame] });
    }
    if (mode === 'viewport')
      changed ||= Math.abs(rect.width - final.width) >= 0.5;
    if (changed) {
      const keyframes = relatives.map((relative, index) => {
        const offset = index / samples;
        const frame: Keyframe = { ...transformKeyframes(relative)[0], offset };
        if (mode === 'viewport')
          frame.clipPath = `inset(0px ${(final.width - rect.width) * (1 - offset)}px 0px 0px)`;
        return frame;
      });
      plans.push({ element, keyframes });
      if (mode === 'media' && mediaGap !== undefined && mediaGap >= 0)
        plans.push(
          ...mediaGapPlans(
            element,
            final,
            worldFrames,
            zoom,
            mediaGap,
            viewport,
          ),
        );
    }
    if (
      element.hasAttribute('data-feed-content') &&
      element.hasAttribute('data-feed-scroll') &&
      Math.abs(transform.scaleX - 1) >= 0.001
    ) {
      for (const label of element.querySelectorAll<HTMLElement>(
        '.feed-group-label',
      )) {
        if (label.hasAttribute('data-sidebar-resize')) continue;
        const bounds = label.getBoundingClientRect();
        if (!isVisible(bounds, final, 240)) continue;
        plans.push({
          element: label,
          keyframes: [
            { '--feed-label-scale-x': transform.scaleX },
            { '--feed-label-scale-x': 1 },
          ],
        });
      }
    }
  }
  return plans;
}

export function createSidebarMotion() {
  let generation = 0;
  let animations: Animation[] = [];
  let clippedMain: HTMLElement | null = null;
  let viewports: { element: HTMLElement; overflow: string }[] = [];
  let connectedShell: HTMLElement | null = null;

  function restoreClip() {
    clippedMain?.style.removeProperty('overflow');
    clippedMain = null;
    for (const { element, overflow } of viewports) {
      if (overflow) element.style.overflow = overflow;
      else element.style.removeProperty('overflow');
    }
    viewports = [];
  }

  const motion = {
    connect(root: HTMLElement) {
      connectedShell = root;
      shellMotions.set(root, motion);
      return { destroy: () => motion.destroy() };
    },
    capture(
      root: HTMLElement | null,
      main: HTMLElement | null,
      watchlist?: WatchlistChange,
    ) {
      const current = ++generation;
      settleResize();
      const snapshots = captureSidebarResize(root, !animationsDisabled());
      if (watchlist) {
        watchlist.element.toggleAttribute('data-sidebar-exit', watchlist.exit);
        const snapshot = snapshots.find(
          (snapshot) => snapshot.element === watchlist.element,
        );
        if (snapshot) {
          snapshot.enter = watchlist.enter;
          snapshot.exit = watchlist.exit;
        }
      }
      for (const animation of animations) animation.cancel();
      animations = [];
      restoreClip();
      clippedMain = main;
      if (main) main.style.overflow = 'visible';
      viewports = snapshots
        .filter((snapshot) => snapshot.mode === 'viewport')
        .map(({ element }) => ({ element, overflow: element.style.overflow }));
      for (const { element } of viewports) element.style.overflow = 'visible';
      return () => {
        if (current !== generation) return [];
        animations = playAnimations(sidebarResizePlans(snapshots));
        if (animations.length === 0) {
          restoreClip();
          root?.dispatchEvent(new Event('sidebar-motion-end'));
          return animations;
        }
        void Promise.allSettled(
          animations.map((animation) => animation.finished),
        ).then(() => {
          if (current !== generation) return;
          for (const { element, exit } of snapshots) {
            if (exit && element.hasAttribute('data-sidebar-exit')) {
              element.style.visibility = 'hidden';
              element.removeAttribute('data-sidebar-exit');
            }
          }
          animations = [];
          restoreClip();
          root?.dispatchEvent(new Event('sidebar-motion-end'));
        });
        return animations;
      };
    },
    destroy() {
      generation += 1;
      for (const animation of animations) animation.cancel();
      animations = [];
      restoreClip();
      if (connectedShell) shellMotions.delete(connectedShell);
      connectedShell = null;
    },
  };
  return motion;
}
