import { formatBytes } from '../providers/utils';
import type { DeviceCopy } from './store';

/** How far a copy that is still arriving got, as a percentage. */
export function copyProgress(copy: DeviceCopy): number | null {
  if (copy.state !== 'downloading' || !copy.size) return null;
  return Math.floor((copy.received / copy.size) * 100);
}

const received = (copy: DeviceCopy) =>
  `${formatBytes(copy.received)} of ${formatBytes(copy.size ?? 0)}`;

/** What a copy's row says about it; `hold` is why it doesn't move right now. */
export function copyStatus(copy: DeviceCopy, hold?: string): string {
  if (copy.paused && copy.state !== 'downloading') return 'Paused';
  switch (copy.state) {
    case 'complete':
      return formatBytes(copy.size ?? 0);
    case 'failed':
      return copy.error ?? 'Failed';
    case 'downloading':
      return [
        `${copy.paused ? 'Paused' : 'Downloading'} ${copyProgress(copy)}%`,
        received(copy),
        copy.paused ? undefined : hold,
      ]
        .filter(Boolean)
        .join(' · ');
    case 'waiting':
      return hold ?? 'Waiting for the server to download it';
    case 'queued':
      return hold ?? 'Queued';
  }
}

/** The shorter status of a copy that transfers, with the `rate` it arrives at. */
export function transferStatus(
  copy: DeviceCopy,
  hold?: string,
  rate?: number | null,
): string {
  if (copy.state !== 'downloading') return copyStatus(copy, hold);
  return [
    copy.paused && 'Paused',
    `${copyProgress(copy)}%`,
    received(copy),
    !copy.paused && (hold ?? (rate && `${formatBytes(rate)}/s`)),
  ]
    .filter(Boolean)
    .join(' · ');
}
