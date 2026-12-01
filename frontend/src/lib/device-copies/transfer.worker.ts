// Writes device copies' media files in place: a synchronous access handle, which only a
// worker may open, adds each chunk without copying what the file already holds.
import { mediaHandle } from './store';
import type { TransferReply, TransferRequest } from './transfer-messages';

type SyncHandle = {
  write(buffer: BufferSource, options?: { at?: number }): number;
  truncate(size: number): void;
  getSize(): number;
  flush(): void;
  close(): void;
};
const scope = self as unknown as {
  postMessage(message: TransferReply): void;
  addEventListener(
    type: 'message',
    listener: (event: MessageEvent<TransferRequest>) => void,
  ): void;
};
const progressInterval = 250;
type Open = {
  id: string;
  transfer: AbortController;
  opening: Promise<SyncHandle>;
};
let open: Open | undefined;

/** The open file of copy `id`; undefined when it closed while opening. */
async function handleFor(id: string) {
  if (open?.id !== id) {
    void close();
    open = {
      id,
      transfer: new AbortController(),
      opening: mediaHandle(id).then((file) =>
        (
          file as FileSystemFileHandle & {
            createSyncAccessHandle(): Promise<SyncHandle>;
          }
        ).createSyncAccessHandle(),
      ),
    };
  }
  const current = open;
  try {
    const handle = await current.opening;
    return current.transfer.signal.aborted
      ? undefined
      : { handle, transfer: current.transfer };
  } catch (error) {
    if (open === current) open = undefined;
    throw error;
  }
}
/** Closes the open file, once it finished opening. */
async function close() {
  const closing = open;
  open = undefined;
  if (!closing) return;
  closing.transfer.abort();
  (await closing.opening.catch(() => undefined))?.close();
}

async function chunk(
  request: Extract<TransferRequest, { type: 'chunk' }>,
): Promise<TransferReply> {
  const opened = await handleFor(request.id);
  // Closed before it opened: nothing arrived.
  if (!opened)
    return {
      type: 'written',
      request: request.request,
      received: request.position,
    };
  const { handle, transfer } = opened;
  let at = Math.min(handle.getSize(), request.position);
  handle.truncate(at);
  try {
    const response = await fetch(request.url, {
      credentials: 'include',
      headers: { ...request.headers, Range: `bytes=${at}-${request.end}` },
      cache: 'no-store',
      signal: transfer.signal,
    });
    if (!response.ok) {
      const value = await response.json().catch(() => null);
      return {
        type: 'refused',
        request: request.request,
        status: response.status,
        code: value?.error?.code ?? 'request_failed',
        message: value?.error?.message ?? `Request failed (${response.status})`,
      };
    }
    // A server that ignores the range sends the whole file from its start.
    if (response.status !== 206) at = 0;
    const reader = response.body!.getReader();
    let reported = performance.now();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      at += handle.write(value, { at });
      if (performance.now() - reported >= progressInterval) {
        reported = performance.now();
        scope.postMessage({
          type: 'progress',
          request: request.request,
          received: at,
        });
      }
    }
  } catch (error) {
    // Stopped by its copy closing: what arrived until then stays.
    if (transfer.signal.aborted)
      return { type: 'written', request: request.request, received: at };
    throw error;
  }
  handle.flush();
  return { type: 'written', request: request.request, received: at };
}

scope.addEventListener('message', ({ data }) => {
  void (async (): Promise<TransferReply> => {
    try {
      if (data.type === 'close') {
        if (open?.id === data.id) await close();
        return { type: 'closed', request: data.request };
      }
      return await chunk(data);
    } catch (error) {
      return {
        type: 'failed',
        request: data.request,
        message: error instanceof Error ? error.message : String(error),
        full:
          error instanceof DOMException && error.name === 'QuotaExceededError',
      };
    }
  })().then((reply) => scope.postMessage(reply));
});
