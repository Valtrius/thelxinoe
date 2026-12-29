import { SvelteSet } from 'svelte/reactivity';
import { errorMessage } from './api';
import { inBackground } from './page-readiness';
import { pageData, type PageData, type PageRead } from './page-data.svelte';

export type Part<Item> = { items: Item[]; total?: number };

type ListRead<Item, Result extends Part<Item>> = Omit<
  PageRead<Result>,
  'load' | 'key'
> & {
  key: () => string | null;
  /** The part of the list for `key` that starts at `offset`. */
  part: (key: string, limit: number, offset: number) => Promise<Result>;
  id: (item: Item) => string;
  /** How many items a part holds. */
  size?: number;
};

/**
 * A list a page reads part by part as the reader nears its end. Reading it
 * again keeps every part shown.
 */
export class PageList<Item, Result extends Part<Item> = Part<Item>> {
  // Both belong to the list they extend, and end with it.
  private adding = $state.raw<Result>();
  private failed = $state.raw<{ shown: Result; message: string }>();
  private data: PageData<Result>;
  private size: number;

  constructor(private read: ListRead<Item, Result>) {
    this.size = read.size ?? 120;
    this.data = pageData({
      ...read,
      load: (key, _signal, shown) =>
        read.part(key, Math.max(this.size, shown?.items.length ?? 0), 0),
    });
  }

  /** The latest part read, with the items of every part shown. */
  get result() {
    return this.data.value;
  }
  get items(): Item[] {
    return this.data.value?.items ?? [];
  }
  get total() {
    return this.data.value?.total ?? this.items.length;
  }
  get error() {
    return this.data.error;
  }
  get loading() {
    return this.data.loading;
  }
  get key() {
    return this.data.key;
  }
  get extending() {
    return !!this.adding && this.adding === this.data.value;
  }
  /** Why the next part could not be added to what is shown. */
  get extendError() {
    return this.failed && this.failed.shown === this.data.value
      ? this.failed.message
      : '';
  }
  /** Whether its end can be watched for: a read under way decides it anew. */
  get extendable() {
    return (
      !this.loading &&
      !this.extending &&
      !this.extendError &&
      this.items.length < this.total
    );
  }

  refresh = () => this.data.refresh();

  more = async () => {
    const { key } = this.data;
    const shown = this.data.value;
    if (!this.extendable || key === null || !shown) return;
    this.adding = shown;
    // A read that started meanwhile answers for the whole list.
    const superseded = () => this.loading || this.data.value !== shown;
    try {
      const part = await inBackground(() =>
        this.read.part(key, this.size, shown.items.length),
      );
      if (superseded()) return;
      const known = new SvelteSet(shown.items.map(this.read.id));
      const added = part.items.filter((item) => !known.has(this.read.id(item)));
      const items = [...shown.items, ...added];
      this.data.set({
        ...shown,
        items,
        // A part with nothing new ends the list until it is read again.
        total: added.length ? part.total : items.length,
      });
    } catch (caught) {
      if (!superseded()) this.failed = { shown, message: errorMessage(caught) };
    } finally {
      if (this.adding === shown) this.adding = undefined;
    }
  };

  /** Tries the part that failed again. */
  retry = () => {
    this.failed = undefined;
    return this.more();
  };

  /** An attachment for the end of the list, reading on as it nears. */
  nearEnd = (node: HTMLElement) => {
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void this.more();
      },
      { root: node.closest('[data-feed-scroll]'), rootMargin: '150% 0px' },
    );
    observer.observe(node);
    return () => observer.disconnect();
  };
}

export const pageList = <Item, Result extends Part<Item> = Part<Item>>(
  read: ListRead<Item, Result>,
) => new PageList<Item, Result>(read);
