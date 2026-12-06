import { api, ApiError, serverUrl, clientApi } from '../api';
import { capabilities, type MediaChoice, type Preferences } from '../playback';
import type { Chapter } from '../chapters';
import {
  clearCopies,
  deviceStorageSupported,
  listCopies,
  readCopy,
  readOwner,
  removeCopy,
  saveCopy,
  writeExtra,
  writeOwner,
  type CopySubtitle,
  type DeviceCopy,
  type Owner,
} from './store';
import { forgetPlayback, syncPlayback } from './journal';
import { TransferRate } from './rate';
import type { TransferReply, TransferRequest } from './transfer-messages';

/** What a device copy is saved from. */
export type CopySource = {
  id: string;
  kind: DeviceCopy['kind'];
  title: string;
  detail?: string;
  fileId?: string;
  artwork?: string;
};
type Described =
  | { state: 'waiting'; requested: boolean }
  /** The server converts the file; `progress` is its share done, once known. */
  | { state: 'preparing'; progress: number | null }
  | {
      state: 'ready';
      media_id: string;
      file_id: string;
      generation: string;
      edition: string;
      size: number;
      duration: number;
      video: boolean;
      chapters: Chapter[];
      subtitles: CopySubtitle[];
      forced_subtitle: string | null;
      prepared: string | null;
    };
export type CopySettings = {
  /** Copies also download over mobile data. */
  mobileData: boolean;
  /** A copy played to its end is deleted. */
  deleteWatched: boolean;
};

const chunkSize = 16 * 1024 * 1024;
const settingsKey = 'thelxinoe:device-copies:settings';
const retryDelay = 15_000;
/** How often a copy the server converts asks how far it got. */
const preparingDelay = 5000;
const finishedFor = 5000;
const transferLock = 'thelxinoe:device-copies';
const noSpace = 'Not enough space on this device';

/** What the tabs of this browser tell each other about its copies. */
type CopiesMessage =
  /** The copies on disk changed. */
  | { type: 'changed' }
  /** Asks the tab that transfers to delete copy `id`, whose file it may hold. */
  | { type: 'remove'; id: string };
const full = (error: unknown) =>
  error instanceof DOMException && error.name === 'QuotaExceededError';

type NetworkInformation = EventTarget & { type?: string };
const connection = () =>
  (navigator as Navigator & { connection?: NetworkInformation }).connection;

function readSettings(): CopySettings {
  try {
    return {
      mobileData: false,
      deleteWatched: false,
      ...JSON.parse(localStorage.getItem(settingsKey) ?? '{}'),
    };
  } catch {
    return { mobileData: false, deleteWatched: false };
  }
}
const headers = {
  'X-Thelxinoe-Client': '1',
  'X-Thelxinoe-API': String(clientApi),
};
function query(copy: DeviceCopy) {
  return new URLSearchParams({
    media: copy.media_id,
    file: copy.file_id!,
    generation: copy.generation!,
    ...(copy.prepared && { prepared: copy.prepared }),
  });
}
const offline = (error: unknown) => !(error instanceof ApiError);

/** What plays copy `copy`. */
export function copyChoice(copy: DeviceCopy): MediaChoice {
  return {
    id: copy.media_id,
    kind: copy.kind,
    title: copy.detail ? `${copy.detail} · ${copy.title}` : copy.title,
    fileId: copy.file_id,
  };
}

/**
 * The device copies of this browser, and the transfers that fill them: one file at a
 * time, in chunks that continue where the last one stopped.
 */
class DeviceCopies {
  readonly supported = deviceStorageSupported();
  items = $state<DeviceCopy[]>([]);
  /** A signed-in account can save copies; offline, the stored ones only play. */
  active = $state(false);
  /** Why a copy that isn't finished doesn't move right now. */
  holds = $state<Record<string, string>>({});
  settings = $state(readSettings());
  usage = $state<{ used: number; quota: number } | null>(null);
  /** This tab transfers the copies; the browser's other tabs wait for it to close. */
  transfers = $state(false);
  /** The copy that transfers, or the next one to. */
  current = $state<string | null>(null);
  /** Bytes per second the current copy arrives at. */
  rate = $state<number | null>(null);
  /** The copy that just completed or failed, for a few seconds. */
  finished = $state<string | null>(null);
  /** The browser tells whether it uses mobile data. */
  readonly knowsConnection =
    typeof connection()?.type === 'string' && connection()?.type !== 'unknown';
  private owner?: Owner;
  private running = false;
  /** Bumped when the copies close, so a transfer in flight stops. */
  private epoch = 0;
  private retryAt = new Map<string, number>();
  private wake?: () => void;
  private worker?: Worker;
  private replies = new Map<number, (reply: TransferReply) => void>();
  private requests = 0;
  private listening = false;
  private writes = new Map<string, Promise<unknown>>();
  private meter = new TransferRate();
  private chunk?: { request: number; copy: DeviceCopy };
  private finishedTimer?: ReturnType<typeof setTimeout>;
  private unlock?: () => void;
  private channel?: BroadcastChannel;
  /** Copies the transferring tab was asked to delete, hidden until they are gone. */
  private removing = new Set<string>();
  /** Reads and writes of the copies on disk that must not interleave. */
  private reading = Promise.resolve();

  get(id: string) {
    return this.items.find((copy) => copy.media_id === id);
  }
  /** The copy of `id` that plays, once it is complete. */
  playable(id: string) {
    const copy = this.get(id);
    return copy?.state === 'complete' ? copy : undefined;
  }
  /** This tab shows its transfers until they end. */
  get docked() {
    return (
      this.transfers &&
      (this.unfinished.length > 0 ||
        Boolean(this.finished && this.get(this.finished)))
    );
  }
  /** The copies still to transfer, in the order they were saved. */
  get unfinished() {
    return this.items
      .filter((copy) => copy.state !== 'complete' && copy.state !== 'failed')
      .sort((a, b) => a.saved_at - b.saved_at);
  }

  /** Opens the copies of `owner`, who signed in; another account's copies are deleted. */
  async open(owner: Owner) {
    if (!this.supported) return;
    const epoch = this.epoch;
    const stored = await readOwner().catch(() => undefined);
    if (epoch !== this.epoch) return;
    if (
      stored &&
      (stored.server !== owner.server || stored.user !== owner.user)
    ) {
      await clearCopies();
      forgetPlayback();
    }
    await writeOwner(owner);
    const items = await listCopies();
    // Signed out meanwhile.
    if (epoch !== this.epoch) return;
    this.owner = owner;
    this.active = true;
    this.items = items;
    this.listen();
    this.connect();
    void this.measure();
    void syncPlayback();
    this.claim(epoch);
  }
  /** Opens the copies stored here without the server: they play, nothing transfers. */
  async openOffline() {
    if (!this.supported) return false;
    const stored = await readOwner().catch(() => undefined);
    if (!stored) return false;
    this.items = await listCopies();
    void this.measure();
    return this.items.some((copy) => copy.state === 'complete');
  }
  /** Stops transfers; `forget` deletes every copy, as signing out does. */
  async close(forget: boolean) {
    this.epoch++;
    this.owner = undefined;
    this.active = false;
    this.transfers = false;
    this.unlock?.();
    this.unlock = undefined;
    this.channel?.close();
    this.channel = undefined;
    this.removing.clear();
    this.current = null;
    this.rate = null;
    this.finished = null;
    this.chunk = undefined;
    this.wake?.();
    this.worker?.terminate();
    this.worker = undefined;
    for (const reply of this.replies.values())
      reply({ type: 'failed', request: -1, message: 'Closed' });
    this.replies.clear();
    this.retryAt.clear();
    this.holds = {};
    if (!forget) return;
    this.items = [];
    await Promise.all(this.writes.values());
    await clearCopies().catch(() => {});
    forgetPlayback();
  }

  /** Saves `sources` the device doesn't have yet; they transfer in this order. */
  async save(...sources: CopySource[]) {
    if (!this.owner) return;
    const now = Date.now();
    const saved = sources
      .filter(
        (source, index) =>
          !this.get(source.id) &&
          sources.findIndex((other) => other.id === source.id) === index,
      )
      .map((source, index) => ({
        source,
        copy: {
          media_id: source.id,
          kind: source.kind,
          title: source.title,
          detail: source.detail,
          file_id: source.fileId,
          saved_at: now + index,
          state: 'queued',
          received: 0,
        } satisfies DeviceCopy,
      }));
    if (!saved.length) return;
    this.items = [...saved.map(({ copy }) => copy).reverse(), ...this.items];
    const persistBatch = async (waitForArtwork: boolean) => {
      for (const { source, copy } of saved) {
        const current = this.get(copy.media_id);
        if (!current) continue;
        await this.persist(current);
        if (source.artwork) {
          const artwork = this.saveArtwork(copy.media_id, source.artwork);
          if (waitForArtwork) await artwork;
        }
      }
    };
    if (this.transfers) {
      await persistBatch(false);
    } else {
      // The tab that transfers takes them from the disk, artwork included.
      await this.serially(() => persistBatch(true));
      this.announce();
    }
    // Without persistence the browser may clear copies when space runs low.
    void navigator.storage.persist?.().catch(() => false);
    this.start();
  }
  /** Stops copy `id` where it is, until it is resumed. */
  async pause(id: string) {
    const copy = this.get(id);
    if (!copy || copy.paused) return;
    copy.paused = true;
    this.hold(id);
    this.retryAt.delete(id);
    await this.persist(copy);
    await this.release(id);
    this.wake?.();
  }
  async resume(id: string) {
    const copy = this.get(id);
    if (!copy?.paused) return;
    copy.paused = undefined;
    this.retryAt.delete(id);
    await this.persist(copy);
    this.start();
    this.wake?.();
  }
  async remove(id: string) {
    const copy = this.get(id);
    this.items = this.items.filter((item) => item !== copy);
    // What the server prepared and a request only this copy filed go with it; a complete
    // copy withdrew them already.
    if (copy && copy.state !== 'complete')
      void api('/device-copies/withdraw', 'POST', {
        media_id: id,
        request: Boolean(copy.requested),
      }).catch(() => {});
    if (!this.transfers && (await this.transferredElsewhere())) {
      this.removing.add(id);
      this.channel?.postMessage({ type: 'remove', id } satisfies CopiesMessage);
      return;
    }
    this.hold(id);
    await this.release(id);
    await this.write(id, () => removeCopy(id));
    void this.measure();
    this.announce();
    this.wake?.();
  }
  /** Playback of copy `id` reached its end. */
  async watched(id: string) {
    if (this.settings.deleteWatched && this.playable(id)) await this.remove(id);
  }
  updateSettings(settings: Partial<CopySettings>) {
    this.settings = { ...this.settings, ...settings };
    try {
      localStorage.setItem(settingsKey, JSON.stringify(this.settings));
    } catch {
      // The setting holds until the page reloads.
    }
    this.wake?.();
  }

  private async measure() {
    const estimate = await navigator.storage.estimate?.().catch(() => null);
    if (estimate)
      this.usage = { used: estimate.usage ?? 0, quota: estimate.quota ?? 0 };
  }
  private listen() {
    if (this.listening) return;
    this.listening = true;
    const wake = () => {
      this.retryAt.clear();
      this.wake?.();
      if (this.owner) void syncPlayback();
    };
    window.addEventListener('online', wake);
    connection()?.addEventListener('change', wake);
    // Changed in another tab.
    window.addEventListener('storage', (event) => {
      if (event.key !== settingsKey) return;
      this.settings = readSettings();
      this.wake?.();
    });
  }
  /** Follows what the browser's other tabs do with the copies. */
  private connect() {
    if (this.channel || typeof BroadcastChannel === 'undefined') return;
    const channel = new BroadcastChannel(transferLock);
    channel.addEventListener(
      'message',
      ({ data }: MessageEvent<CopiesMessage>) => {
        if (data.type === 'remove') {
          if (this.transfers) void this.remove(data.id);
        } else void this.serially(() => this.reread());
      },
    );
    this.channel = channel;
  }
  private announce() {
    this.channel?.postMessage({ type: 'changed' } satisfies CopiesMessage);
  }
  private serially(task: () => Promise<unknown>) {
    const done = this.reading.then(task);
    this.reading = done.then(
      () => {},
      () => {},
    );
    return done;
  }
  /** Takes the copies another tab changed on disk. */
  private async reread() {
    const epoch = this.epoch;
    if (!this.transfers) {
      const items = await listCopies(false);
      if (epoch !== this.epoch || this.transfers) return;
      for (const id of this.removing)
        if (!items.some((copy) => copy.media_id === id))
          this.removing.delete(id);
      this.items = items.filter((copy) => !this.removing.has(copy.media_id));
      return;
    }
    // The copies this tab transfers stay as they are; another tab only adds copies.
    for (const { media_id: id } of await listCopies(false)) {
      if (this.get(id)) continue;
      // After a deletion of it still in progress.
      const copy = await this.write(id, () => readCopy(id));
      if (epoch !== this.epoch) return;
      if (copy && !this.get(id)) this.items = [copy, ...this.items];
    }
    this.start();
    this.wake?.();
  }
  /** Another tab holds the transfer lock, and with it the files it writes. */
  private async transferredElsewhere() {
    if (!navigator.locks || !this.active) return false;
    const { held } = await navigator.locks.query();
    return Boolean(held?.some((lock) => lock.name === transferLock));
  }
  private mobileDataBlocked() {
    return (
      this.knowsConnection &&
      !this.settings.mobileData &&
      connection()?.type === 'cellular'
    );
  }
  private hold(id: string, reason?: string) {
    if (reason && id === this.current) this.rate = null;
    if (this.holds[id] === reason) return;
    const holds = { ...this.holds };
    if (reason) holds[id] = reason;
    else delete holds[id];
    this.holds = holds;
  }
  /** Transfers once no other tab of this browser does: they share the files. */
  private claim(epoch: number) {
    const transfer = async () => {
      if (epoch !== this.epoch) return;
      // Another tab may have moved the copies on.
      const items = await listCopies(true);
      if (epoch !== this.epoch) return;
      this.items = items;
      this.transfers = true;
      this.start();
    };
    if (!navigator.locks) {
      void transfer();
      return;
    }
    const released = new Promise<void>((resolve) => (this.unlock = resolve));
    void navigator.locks
      .request(transferLock, async () => {
        await transfer();
        await released;
      })
      .catch(() => {});
  }
  private start() {
    if (this.running || !this.owner || !this.transfers) return;
    this.running = true;
    void this.run(this.epoch).finally(() => (this.running = false));
  }
  private async run(epoch: number) {
    while (epoch === this.epoch) {
      const pending = this.unfinished.filter((copy) => !copy.paused);
      if (!pending.length) {
        this.current = null;
        this.rate = null;
        return;
      }
      const now = Date.now();
      const due = pending.find(
        (copy) => (this.retryAt.get(copy.media_id) ?? 0) <= now,
      );
      if (!due) {
        const next = Math.min(
          ...pending.map((copy) => this.retryAt.get(copy.media_id) ?? now),
        );
        await this.sleep(next - now);
        continue;
      }
      if (this.mobileDataBlocked()) {
        for (const copy of pending)
          this.hold(copy.media_id, 'Waiting for Wi-Fi');
        await this.sleep(Number.POSITIVE_INFINITY);
        continue;
      }
      for (const copy of pending)
        if (this.holds[copy.media_id] === 'Waiting for Wi-Fi')
          this.hold(copy.media_id);
      if (this.current !== due.media_id) {
        this.current = due.media_id;
        this.meter.reset();
        this.rate = null;
      }
      let delay: number;
      try {
        delay = await this.step(due, epoch);
      } catch (error) {
        // What this device can't store waits, and the next copy goes on.
        this.hold(
          due.media_id,
          full(error) ? noSpace : "Couldn't write to this device",
        );
        delay = retryDelay;
      }
      if (delay) this.retryAt.set(due.media_id, Date.now() + delay);
    }
  }
  private sleep(ms: number) {
    return new Promise<void>((resolve) => {
      const timer = Number.isFinite(ms) ? setTimeout(done, ms) : undefined;
      function done() {
        clearTimeout(timer);
        resolve();
      }
      this.wake = done;
    });
  }
  /** Moves `copy` on; returns how long to wait before it is tried again. */
  private async step(copy: DeviceCopy, epoch: number): Promise<number> {
    if (copy.state === 'queued' || copy.state === 'waiting')
      return this.describe(copy, epoch);
    if (copy.received >= (copy.size ?? 0)) {
      await this.finish(copy, epoch);
      return 0;
    }
    const reply = await this.send(
      {
        type: 'chunk',
        id: copy.media_id,
        url: `${serverUrl()}/api/v1/device-copies/file?${query(copy)}`,
        headers,
        position: copy.received,
        end: Math.min(copy.size!, copy.received + chunkSize) - 1,
      },
      copy,
    );
    if (epoch !== this.epoch || this.get(copy.media_id) !== copy) return 0;
    if (reply.type === 'written') {
      copy.received = reply.received;
      this.hold(copy.media_id);
      this.measureRate(copy);
      await this.persist(copy);
      void this.measure();
      return 0;
    }
    // Paused meanwhile.
    if (copy.paused) return 0;
    if (reply.type === 'refused') {
      if (reply.status === 401) {
        window.dispatchEvent(new Event('thelxinoe-session-expired'));
        return retryDelay;
      }
      if (reply.code === 'media_replaced') {
        copy.state = 'queued';
        copy.received = 0;
      } else if (reply.status === 404) {
        this.fail(copy, 'The server no longer has this video');
      } else if (reply.status >= 500) {
        this.hold(copy.media_id, 'Waiting for the server');
        return retryDelay;
      } else this.fail(copy, reply.message);
      await this.persist(copy);
      return 0;
    }
    this.hold(
      copy.media_id,
      reply.type === 'failed' && reply.full
        ? noSpace
        : 'Waiting for the server',
    );
    return retryDelay;
  }
  private async describe(copy: DeviceCopy, epoch: number) {
    let described: Described;
    try {
      const preferences = await api<Preferences>('/playback/preferences');
      described = await api<Described>('/device-copies', 'POST', {
        media_id: copy.media_id,
        file_id: copy.file_id,
        waiting: copy.state === 'waiting',
        options: {
          quality: preferences.quality,
          audio: null,
          subtitle: null,
          capabilities: capabilities(),
        },
      });
    } catch (error) {
      if (epoch !== this.epoch) return 0;
      if (
        offline(error) ||
        (error as ApiError).status >= 500 ||
        // Until the server's library notices the new file.
        (error as ApiError).code === 'media_replaced'
      ) {
        this.hold(copy.media_id, 'Waiting for the server');
        return retryDelay;
      }
      this.fail(copy, String(error));
      await this.persist(copy);
      return 0;
    }
    if (epoch !== this.epoch) return 0;
    if (!this.get(copy.media_id)) {
      // Removed while asking: its withdrawal may have reached the server first.
      if (described.state !== 'ready' || described.prepared)
        void api('/device-copies/withdraw', 'POST', {
          media_id: copy.media_id,
          request: described.state === 'waiting' && described.requested,
        }).catch(() => {});
      return 0;
    }
    if (described.state === 'waiting') {
      copy.state = 'waiting';
      copy.requested ||= described.requested;
      this.hold(copy.media_id);
      await this.persist(copy);
      return retryDelay;
    }
    if (described.state === 'preparing') {
      copy.state = 'waiting';
      this.hold(
        copy.media_id,
        described.progress === null
          ? 'Preparing on the server'
          : `Preparing on the server · ${Math.floor(described.progress * 100)}%`,
      );
      await this.persist(copy);
      return preparingDelay;
    }
    // A different file than the one partly copied starts the copy over.
    if (
      copy.generation !== described.generation ||
      copy.file_id !== described.file_id ||
      copy.prepared !== (described.prepared ?? undefined)
    )
      copy.received = 0;
    Object.assign(copy, {
      state: 'downloading',
      file_id: described.file_id,
      generation: described.generation,
      edition: described.edition,
      size: described.size,
      duration: described.duration,
      video: described.video,
      chapters: described.chapters,
      subtitles: described.subtitles,
      forced_subtitle: described.forced_subtitle ?? undefined,
      prepared: described.prepared ?? undefined,
    } satisfies Partial<DeviceCopy>);
    this.hold(copy.media_id);
    await this.persist(copy);
    return 0;
  }
  private async finish(copy: DeviceCopy, epoch: number) {
    await this.release(copy.media_id);
    for (const subtitle of copy.subtitles ?? []) {
      const response = await fetch(
        `${serverUrl()}/api/v1/device-copies/subtitles/${encodeURIComponent(subtitle.id)}?${query(copy)}`,
        { credentials: 'include', headers },
      ).catch(() => null);
      if (epoch !== this.epoch) return;
      if (!response?.ok) {
        const answer = await response?.json().catch(() => null);
        if (epoch !== this.epoch) return;
        if (answer?.error?.code === 'media_replaced') {
          copy.state = 'queued';
          copy.received = 0;
          await this.persist(copy);
        } else if (
          response &&
          response.status < 500 &&
          response.status !== 401
        ) {
          // A track the server can't give any more: the copy plays without it.
          copy.subtitles = copy.subtitles!.filter(
            (item) => item.id !== subtitle.id,
          );
          continue;
        } else {
          this.hold(copy.media_id, 'Waiting for the server');
          this.retryAt.set(copy.media_id, Date.now() + retryDelay);
        }
        return;
      }
      const vtt = await response.blob();
      await this.write(copy.media_id, async () => {
        if (this.get(copy.media_id) === copy)
          await writeExtra(
            copy.media_id,
            `subtitle-${encodeURIComponent(subtitle.id)}.vtt`,
            vtt,
          );
      });
    }
    copy.state = 'complete';
    this.hold(copy.media_id);
    this.flash(copy.media_id);
    await this.persist(copy);
    if (copy.requested)
      void api('/device-copies/withdraw', 'POST', {
        media_id: copy.media_id,
      }).catch(() => {});
    void this.measure();
  }
  private fail(copy: DeviceCopy, message: string) {
    copy.state = 'failed';
    copy.error = message;
    this.hold(copy.media_id);
    this.flash(copy.media_id);
  }
  private flash(id: string) {
    this.finished = id;
    clearTimeout(this.finishedTimer);
    this.finishedTimer = setTimeout(() => {
      if (this.finished === id) this.finished = null;
    }, finishedFor);
  }
  private measureRate(copy: DeviceCopy) {
    if (copy.paused) return;
    this.meter.add(performance.now(), copy.received);
    this.rate = this.meter.get();
  }
  /**
   * Runs `task` after the earlier writes of copy `id`, so deleting a copy never races
   * a write that would bring its folder back.
   */
  private write<T>(id: string, task: () => Promise<T>) {
    const result = (this.writes.get(id) ?? Promise.resolve()).then(task);
    this.writes.set(
      id,
      result.catch(() => {}),
    );
    return result;
  }
  private persist(copy: DeviceCopy) {
    return this.write(copy.media_id, async () => {
      if (this.get(copy.media_id) !== copy) return;
      await saveCopy($state.snapshot(copy));
      // The other tabs show how far it got.
      if (this.transfers) this.announce();
    });
  }
  private async saveArtwork(id: string, url: string) {
    // Same-origin artwork carries the session; YouTube's images allow any origin.
    const response = await fetch(url).catch(() => null);
    const copy = this.get(id);
    if (!response?.ok || !copy) return;
    const artwork = await response.blob();
    await this.write(id, async () => {
      if (this.get(id) !== copy) return;
      await writeExtra(id, 'artwork', artwork);
      copy.artwork = true;
    });
    await this.persist(copy);
  }
  /** Closes the media file of copy `id`, so it can be read or deleted. */
  private async release(id: string) {
    if (this.worker) await this.send({ type: 'close', id });
  }
  private send(
    message:
      | Omit<Extract<TransferRequest, { type: 'chunk' }>, 'request'>
      | Omit<Extract<TransferRequest, { type: 'close' }>, 'request'>,
    copy?: DeviceCopy,
  ): Promise<TransferReply> {
    this.worker ??= this.createWorker();
    const request = ++this.requests;
    if (copy) this.chunk = { request, copy };
    return new Promise((resolve) => {
      this.replies.set(request, resolve);
      this.worker!.postMessage({ ...message, request } as TransferRequest);
    });
  }
  private createWorker() {
    const worker = new Worker(
      new URL('./transfer.worker.ts', import.meta.url),
      {
        type: 'module',
      },
    );
    worker.addEventListener(
      'message',
      ({ data }: MessageEvent<TransferReply>) => {
        if (data.type === 'progress') {
          const copy = this.chunk?.request === data.request && this.chunk.copy;
          if (copy && this.get(copy.media_id) === copy && !copy.paused) {
            copy.received = data.received;
            this.measureRate(copy);
          }
          return;
        }
        const reply = this.replies.get(data.request);
        this.replies.delete(data.request);
        reply?.(data);
      },
    );
    return worker;
  }
}

export const deviceCopies = new DeviceCopies();
