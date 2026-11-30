import { api, ApiError, serverUrl, clientApi } from '../api';
import { capabilities, type Preferences } from '../playback';
import type { Chapter } from '../chapters';
import {
  clearCopies,
  deviceStorageSupported,
  listCopies,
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
  });
}
const offline = (error: unknown) => !(error instanceof ApiError);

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

  get(id: string) {
    return this.items.find((copy) => copy.media_id === id);
  }
  /** The copy of `id` that plays, once it is complete. */
  playable(id: string) {
    const copy = this.get(id);
    return copy?.state === 'complete' ? copy : undefined;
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
    void this.measure();
    void syncPlayback();
    this.start();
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
    await clearCopies().catch(() => {});
    forgetPlayback();
  }

  async save(source: CopySource) {
    if (!this.owner || this.get(source.id)) return;
    const copy: DeviceCopy = {
      media_id: source.id,
      kind: source.kind,
      title: source.title,
      detail: source.detail,
      file_id: source.fileId,
      saved_at: Date.now(),
      state: 'queued',
      received: 0,
    };
    this.items = [copy, ...this.items];
    await saveCopy(copy);
    if (source.artwork) void this.saveArtwork(copy.media_id, source.artwork);
    // Without persistence the browser may clear copies when space runs low.
    void navigator.storage.persist?.().catch(() => false);
    this.start();
  }
  async remove(id: string) {
    this.items = this.items.filter((copy) => copy.media_id !== id);
    this.hold(id);
    await this.release(id);
    await removeCopy(id);
    void this.measure();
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
  }
  private mobileDataBlocked() {
    return (
      this.knowsConnection &&
      !this.settings.mobileData &&
      connection()?.type === 'cellular'
    );
  }
  private hold(id: string, reason?: string) {
    if (this.holds[id] === reason) return;
    const holds = { ...this.holds };
    if (reason) holds[id] = reason;
    else delete holds[id];
    this.holds = holds;
  }
  private start() {
    if (this.running || !this.owner) return;
    this.running = true;
    void this.run(this.epoch).finally(() => (this.running = false));
  }
  private async run(epoch: number) {
    while (epoch === this.epoch) {
      const pending = this.items.filter(
        (copy) => copy.state !== 'complete' && copy.state !== 'failed',
      );
      if (!pending.length) return;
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
      const delay = await this.step(due, epoch);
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
    const reply = await this.send({
      type: 'chunk',
      id: copy.media_id,
      url: `${serverUrl()}/api/v1/device-copies/file?${query(copy)}`,
      headers,
      position: copy.received,
      end: Math.min(copy.size!, copy.received + chunkSize) - 1,
    });
    if (epoch !== this.epoch || !this.get(copy.media_id)) return 0;
    if (reply.type === 'written') {
      copy.received = reply.received;
      this.hold(copy.media_id);
      await this.persist(copy);
      void this.measure();
      return 0;
    }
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
    this.hold(copy.media_id, 'Waiting for the server');
    return retryDelay;
  }
  private async describe(copy: DeviceCopy, epoch: number) {
    let described: Described;
    try {
      const preferences = await api<Preferences>('/playback/preferences');
      described = await api<Described>('/device-copies', 'POST', {
        media_id: copy.media_id,
        file_id: copy.file_id,
        options: {
          quality: preferences.quality,
          audio: null,
          subtitle: null,
          capabilities: capabilities(),
        },
      });
    } catch (error) {
      if (epoch !== this.epoch) return 0;
      if (offline(error) || (error as ApiError).status >= 500) {
        this.hold(copy.media_id, 'Waiting for the server');
        return retryDelay;
      }
      this.fail(copy, String(error));
      await this.persist(copy);
      return 0;
    }
    if (epoch !== this.epoch || !this.get(copy.media_id)) return 0;
    if (described.state === 'waiting') {
      copy.state = 'waiting';
      copy.requested ||= described.requested;
      this.hold(copy.media_id);
      await this.persist(copy);
      return retryDelay;
    }
    // A different file than the one partly copied starts the copy over.
    if (
      copy.generation !== described.generation ||
      copy.file_id !== described.file_id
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
        if (response?.status === 409) {
          copy.state = 'queued';
          copy.received = 0;
          await this.persist(copy);
        } else {
          this.hold(copy.media_id, 'Waiting for the server');
          this.retryAt.set(copy.media_id, Date.now() + retryDelay);
        }
        return;
      }
      await writeExtra(
        copy.media_id,
        `subtitle-${encodeURIComponent(subtitle.id)}.vtt`,
        await response.blob(),
      );
    }
    copy.state = 'complete';
    this.hold(copy.media_id);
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
  }
  private async persist(copy: DeviceCopy) {
    if (this.get(copy.media_id)) await saveCopy($state.snapshot(copy));
  }
  private async saveArtwork(id: string, url: string) {
    // Same-origin artwork carries the session; YouTube's images allow any origin.
    const response = await fetch(url).catch(() => null);
    if (!response?.ok || !this.get(id)) return;
    await writeExtra(id, 'artwork', await response.blob());
    const copy = this.get(id);
    if (!copy) return;
    copy.artwork = true;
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
  ): Promise<TransferReply> {
    this.worker ??= this.createWorker();
    const request = ++this.requests;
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
        const reply = this.replies.get(data.request);
        this.replies.delete(data.request);
        reply?.(data);
      },
    );
    return worker;
  }
}

export const deviceCopies = new DeviceCopies();
