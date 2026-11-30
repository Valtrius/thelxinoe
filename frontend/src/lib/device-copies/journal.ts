import { api, ApiError } from '../api';

/**
 * Playback of a device copy the server has not recorded: played away from it, or while
 * its reports failed. Kept in this browser until the server takes it.
 */
export type PlayedSpan = {
  id: string;
  media_id: string;
  file_id: string;
  generation: string;
  edition: string;
  duration: number;
  started_at: number;
  ended_at: number;
  position: number;
  active_seconds: number;
  /** Its player still reports to it. */
  open: boolean;
};

const journalKey = 'thelxinoe:device-copies:played';
const positionsKey = 'thelxinoe:device-copies:positions';
/** A span its player stopped updating this long ago ended without a stop, as a closed tab. */
const abandoned = 120_000;

function read<T>(key: string, fallback: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? 'null') as T) ?? fallback;
  } catch {
    return fallback;
  }
}
function write(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Without storage the span is lost, as playback without a server always was.
  }
}

export function recordSpan(span: PlayedSpan) {
  const spans = read<PlayedSpan[]>(journalKey, []).filter(
    (item) => item.id !== span.id,
  );
  write(journalKey, [...spans, span]);
}
export function dropSpan(id: string) {
  write(
    journalKey,
    read<PlayedSpan[]>(journalKey, []).filter((item) => item.id !== id),
  );
}
export function pendingSpans(now = Date.now()) {
  return read<PlayedSpan[]>(journalKey, []).filter(
    (span) => !span.open || now - span.ended_at >= abandoned,
  );
}

/** Where this browser last left each copy, for playback away from the server. */
export function localPosition(id: string): number | undefined {
  return read<Record<string, number>>(positionsKey, {})[id];
}
export function rememberPosition(id: string, position: number) {
  write(positionsKey, {
    ...read<Record<string, number>>(positionsKey, {}),
    [id]: position,
  });
}

export function forgetPlayback() {
  try {
    localStorage.removeItem(journalKey);
    localStorage.removeItem(positionsKey);
  } catch {
    // Nothing was stored.
  }
}

let syncing: Promise<void> | undefined;
/** Sends the spans the server has not recorded, one at a time; those it took or refused are dropped. */
export function syncPlayback() {
  return (syncing ??= (async () => {
    try {
      for (;;) {
        const [span] = pendingSpans();
        if (!span) return;
        // Only this browser follows whether a span is still open.
        const item = { ...span, open: undefined };
        try {
          await api('/device-copies/played', 'POST', { items: [item] });
        } catch (error) {
          // A span the server can't read never will.
          if (!(error instanceof ApiError && error.status === 400)) return;
        }
        dropSpan(span.id);
      }
    } finally {
      syncing = undefined;
    }
  })());
}
