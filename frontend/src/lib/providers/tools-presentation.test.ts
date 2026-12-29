import { describe, expect, it } from 'vitest';
import type { ToolPackage, ToolView } from './tools-api';
import {
  availableToolUpdate,
  executableSelectionKey,
  previousVersion,
} from './tools-presentation';

const current: ToolPackage = {
  id: 'mpv-current',
  tool: 'mpv',
  version: '1',
  channel: 'stable',
  recommended: false,
  url: '',
  sha256: '',
  size: 1,
  format: 'zip',
  entry: 'mpv.exe',
  provider: '',
  homepage: '',
  sourceUrl: '',
  license: '',
  publishedAt: '2026-01-01',
  dependencies: [],
};
const newer: ToolPackage = {
  ...current,
  id: 'mpv-new',
  version: '2',
  recommended: true,
  publishedAt: '2026-02-01',
};
function tool(): ToolView {
  return {
    id: 'mpv',
    preference: {
      source: 'managed',
      customPath: null,
      active: current.id,
      previous: null,
      updatePolicy: 'manual',
      channel: 'stable',
      enabled: true,
      heldVersions: [],
    },
    diagnostic: { kind: 'mpv', detected: true, version: 'mpv 1' },
    checkedAt: '2026-09-14T12:00:00Z',
    selectedPath: null,
    importedPaths: [],
    versions: [current, newer],
    installed: [
      {
        package: current,
        installedAt: '',
        directory: '',
        versionOutput: 'mpv 1',
      },
    ],
    inUse: [],
  };
}

describe('tool versions', () => {
  it('respects held versions, release channel, and publication ordering', () => {
    const item = tool();
    expect(availableToolUpdate(item)).toBeDefined();
    expect(availableToolUpdate(item)).toEqual(newer);
    item.preference.heldVersions = [newer.id];
    expect(availableToolUpdate(item)).toBeUndefined();
    item.preference.heldVersions = [];
    item.versions = [{ ...newer, channel: 'nightly' }];
    expect(availableToolUpdate(item)).toBeUndefined();
    item.versions = [{ ...newer, publishedAt: '2025-12-01' }];
    expect(availableToolUpdate(item)).toBeUndefined();
  });

  it('tells going back from returning to the version left by a rollback', () => {
    const item = tool();
    expect(previousVersion(item)).toBeUndefined();
    item.installed.push({ ...item.installed[0], package: newer });
    item.preference.previous = newer.id;
    expect(previousVersion(item)).toEqual({ item: newer, older: false });
    item.preference.active = newer.id;
    item.preference.previous = current.id;
    expect(previousVersion(item)).toEqual({ item: current, older: true });
  });

  it('uses the selected managed executable path even before a diagnostic is cached', () => {
    const item = tool();
    item.diagnostic = null;
    item.selectedPath = 'C:/example/managed/mpv.exe';
    expect(executableSelectionKey(item)).toBe(
      'managed:C:/example/managed/mpv.exe:mpv-current',
    );
  });

  it.each(['system', 'custom'] as const)(
    'keys a %s executable by its checked version, not a retained managed package',
    (source) => {
      const item = tool();
      item.preference.source = source;
      item.selectedPath = source === 'custom' ? 'C:/example/mpv.exe' : null;
      item.diagnostic = {
        kind: 'mpv',
        detected: true,
        path: 'C:/example/mpv.exe',
        version: 'mpv 1',
      };
      const previous = executableSelectionKey(item);
      expect(previous).toBe(`${source}:C:/example/mpv.exe:mpv 1`);
      item.diagnostic.version = 'mpv 2';
      expect(executableSelectionKey(item)).toBe(
        `${source}:C:/example/mpv.exe:mpv 2`,
      );
      expect(executableSelectionKey(item)).not.toBe(previous);
      item.preference.active = newer.id;
      expect(executableSelectionKey(item)).toBe(
        `${source}:C:/example/mpv.exe:mpv 2`,
      );
    },
  );
});
