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
let open:
  { id: string; handle: SyncHandle; transfer: AbortController } | undefined;

async function handleFor(id: string) {
  if (open?.id === id) return open;
  close();
  const file = (await mediaHandle(id)) as FileSystemFileHandle & {
    createSyncAccessHandle(): Promise<SyncHandle>;
  };
  open = {
    id,
    handle: await file.createSyncAccessHandle(),
    transfer: new AbortController(),
  };
  return open;
}
function close() {
  open?.transfer.abort();
  open?.handle.close();
  open = undefined;
}

async function chunk(
  request: Extract<TransferRequest, { type: 'chunk' }>,
): Promise<TransferReply> {
  const { handle, transfer } = await handleFor(request.id);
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
        if (open?.id === data.id) close();
        return { type: 'closed', request: data.request };
      }
      return await chunk(data);
    } catch (error) {
      return {
        type: 'failed',
        request: data.request,
        message: error instanceof Error ? error.message : String(error),
      };
    }
  })().then((reply) => scope.postMessage(reply));
});
