import { linuxDesktop } from '../api';
import {
  isPlugin,
  type ToolOperation,
  type ToolPackage,
  type ToolView,
} from './tools-api';

export function activeToolPackage(tool: ToolView) {
  return tool.installed.find(
    (item) => item.package.id === tool.preference.active,
  );
}

export function availableToolUpdate(tool: ToolView) {
  const active = activeToolPackage(tool);
  if (
    !active ||
    tool.preference.source !== 'managed' ||
    (isPlugin(tool.id) && !tool.preference.enabled)
  )
    return undefined;
  return tool.versions.find(
    (version) =>
      version.recommended &&
      version.channel === tool.preference.channel &&
      version.id !== active.package.id &&
      Date.parse(version.publishedAt) >=
        Date.parse(active.package.publishedAt) &&
      !tool.preference.heldVersions.includes(version.id),
  );
}

export const displayToolPath = (path: string | null | undefined) =>
  (linuxDesktop ? path : path?.replaceAll('/', '\\')) ?? '';
export function executableSelectionKey(tool: ToolView): string | null {
  const path = tool.selectedPath ?? tool.diagnostic?.path;
  const version =
    tool.preference.source === 'managed'
      ? tool.preference.active
      : tool.diagnostic?.version;
  return path ? `${tool.preference.source}:${path}:${version ?? ''}` : null;
}
export const toolOperationActive = (operation: ToolOperation | null) =>
  operation?.phase === 'downloading' || operation?.phase === 'verifying';

/** Versions tracked by commit have no number worth showing. */
export const packageVersion = (item: ToolPackage) =>
  /^[0-9a-f]{12}$/.test(item.version)
    ? item.publishedAt.slice(0, 10)
    : item.version;

export interface PreviousVersion {
  item: ToolPackage;
  older: boolean;
}

/** The other installed version, with whether choosing it goes back in time. */
export function previousVersion(tool: ToolView): PreviousVersion | undefined {
  const active = activeToolPackage(tool)?.package;
  const item = tool.installed.find(
    (entry) => entry.package.id === tool.preference.previous,
  )?.package;
  if (!active || !item || item.id === active.id) return undefined;
  return {
    item,
    older: Date.parse(item.publishedAt) <= Date.parse(active.publishedAt),
  };
}
