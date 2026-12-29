import { untrack } from 'svelte';
import { errorMessage } from './api';
import { navigationCache, type PageSource } from './navigation-cache';
import { inBackground, trackPageWork, untilAborted } from './page-readiness';
import { RefreshTask } from './refresh-task';
import { revisions, type Revision } from './server-events.svelte';
import { isServerUpdateInterruption } from './server-updates';
import { captureSession } from './session';

/** How a page takes a result in. `RowMotion` is one. */
export type PageMotion = {
  /** A read that will replace what is shown has started. */
  hold?: () => void;
  /** It ended without a result to show. */
  release?: () => void;
  commit: (
    apply: () => void,
    change: { live: boolean },
  ) => void | Promise<void>;
};

export type PageRead<T> = {
  /**
   * What the value answers. A new key drops the read under way and reads at
   * once; null reads nothing. Defaults to one value for the page's life.
   */
  key?: () => string | null;
  /** `shown` is the value on the page when it answers the same key. */
  load: (key: string, signal: AbortSignal, shown: T | undefined) => Promise<T>;
  /** The server events that make the value stale. */
  stale?: Revision | Revision[];
  /** Milliseconds between reads while the page is visible. */
  every?: number | (() => number);
  /**
   * Keeps the value for the next visit. The load may be shared with another
   * page, so it is not cancelled.
   */
  cache?: PageSource;
  /** The page appears without waiting for it. */
  background?: boolean;
  motion?: PageMotion;
};

/**
 * One value a page reads from the server, kept current while the page is open.
 * Create it while the component initializes.
 *
 * A failed read keeps the value it could not renew, and drops the value of an
 * earlier key.
 */
export class PageData<T> {
  /** Stays on show while the value of a new key is on its way. */
  value = $state<T>();
  /** The page may report its own failures here. The next result clears it. */
  error = $state('');
  loading = $state(true);
  private wanted = $state<string | null>(null);
  private answered = $state<string | null>(null);
  private motion: PageMotion;
  private task: RefreshTask;

  constructor(private read: PageRead<T>) {
    this.motion = read.motion ?? { commit: (apply) => apply() };
    this.task = new RefreshTask(this.run, read.every ?? Infinity);
    $effect(() => this.task.start(false));
    $effect(() => {
      const key = read.key ? read.key() : '';
      untrack(() => this.open(key));
    });
    const stale = [read.stale ?? []].flat();
    let seen: number | undefined;
    $effect(() => {
      // Revisions only ever grow.
      const next = stale.reduce((sum, name) => sum + revisions[name], 0);
      untrack(() => {
        if (seen !== undefined && seen !== next && this.wanted !== null)
          // Dropping the read under way would let a burst of events starve it.
          void this.task.refresh();
        seen = next;
      });
    });
  }

  /** The value, unless it answers an earlier key. */
  get current(): T | undefined {
    return this.answered === this.wanted ? this.value : undefined;
  }

  /** The key the value answers. */
  get key(): string | null {
    return this.answered;
  }

  /**
   * Reads again after a change made here, which a read already under way may
   * have missed. Resolves once the page shows the result or its error.
   */
  refresh = (): Promise<void> => untrack(this.task.restart);

  /** Shows a change made on the page. A read already under way starts over. */
  set(value: T) {
    this.value = value;
    if (this.read.cache && this.answered !== null)
      navigationCache.update(this.read.cache, this.answered, value);
    if (this.loading) void this.task.restart();
  }

  private open(key: string | null) {
    if (key !== null && key === this.wanted) return;
    this.wanted = key;
    this.error = '';
    this.loading = key !== null;
    if (key === null) {
      this.value = undefined;
      this.answered = null;
    } else this.motion.hold?.();
    void this.task.restart();
  }

  private run = async (signal: AbortSignal) => {
    const { read, wanted: key } = this;
    if (key === null) return;
    const ownsSession = captureSession();
    const owns = () => !signal.aborted && ownsSession();
    const replacing = key !== this.answered;
    const commit = async (apply: () => void) => {
      if (owns()) await this.motion.commit(apply, { live: !replacing });
    };
    const show = (value: T) =>
      commit(() => {
        this.value = value;
        this.answered = key;
        this.error = '';
      });
    this.loading = true;
    try {
      const result = () =>
        read.cache
          ? this.revisit(read.cache, key, replacing, show)
          : trackPageWork(async () => {
              const shown = replacing ? undefined : this.value;
              await show(
                await untilAborted(read.load(key, signal, shown), signal),
              );
            });
      await untilAborted(
        read.background ? inBackground(result) : result(),
        signal,
      );
    } catch (caught) {
      if (signal.aborted) throw caught;
      if (!owns()) return;
      if (isServerUpdateInterruption(caught)) {
        this.motion.release?.();
        return;
      }
      await commit(() => {
        if (replacing) {
          this.value = undefined;
          this.answered = null;
        }
        this.error = errorMessage(caught);
      });
    } finally {
      if (!signal.aborted) this.loading = false;
    }
  };

  private revisit(
    source: PageSource,
    key: string,
    replacing: boolean,
    show: (value: T) => Promise<void>,
  ) {
    const { signal } = new AbortController();
    const shown = replacing ? undefined : this.value;
    let restoring = true;
    const reading = navigationCache.read<T>(
      source,
      key,
      () => this.read.load(key, signal, shown),
      // The page already shows its own copy of the snapshot, or a later one.
      (value) => (restoring && !replacing ? undefined : show(value)),
      replacing ? undefined : 0,
    );
    restoring = false;
    return reading;
  }
}

export const pageData = <T>(read: PageRead<T>) => new PageData(read);
