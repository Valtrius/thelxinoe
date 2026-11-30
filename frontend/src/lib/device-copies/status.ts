import { formatBytes } from '../providers/utils';
import type { DeviceCopy } from './store';

/** How far a copy that is still arriving got, as a percentage. */
export function copyProgress(copy: DeviceCopy): number | null {
  if (copy.state !== 'downloading' || !copy.size) return null;
  return Math.floor((copy.received / copy.size) * 100);
}

/** What a copy's row says about it; `hold` is why it doesn't move right now. */
export function copyStatus(copy: DeviceCopy, hold?: string): string {
  switch (copy.state) {
    case 'complete':
      return formatBytes(copy.size ?? 0);
    case 'failed':
      return copy.error ?? 'Failed';
    case 'downloading':
      return [
        `Downloading ${copyProgress(copy)}%`,
        `${formatBytes(copy.received)} of ${formatBytes(copy.size ?? 0)}`,
        hold,
      ]
        .filter(Boolean)
        .join(' · ');
    case 'waiting':
      return hold ?? 'Waiting for the server to download it';
    case 'queued':
      return hold ?? 'Queued';
  }
}
