import { invoke as call } from '@tauri-apps/api/core';
import type { ExecutableDiagnostic } from './types';
export type ToolId =
  | 'mpv'
  | 'ytdlp'
  | 'streamlink'
  | 'ffmpeg'
  | 'deno'
  | 'uosc'
  | 'thumbfast'
  | 'sub-select';
export type ToolSource = 'system' | 'custom' | 'managed';
export interface ToolPreference {
  source: ToolSource;
  customPath: string | null;
  active: string | null;
  previous: string | null;
  updatePolicy: 'automatic' | 'manual';
  channel: string;
  enabled: boolean;
  heldVersions: string[];
}
export interface ToolPackage {
  id: string;
  tool: ToolId;
  version: string;
  channel: string;
  recommended: boolean;
  url: string;
  sha256: string;
  size: number;
  format: string;
  entry: string;
  provider: string;
  homepage: string;
  sourceUrl: string;
  license: string;
  publishedAt: string;
  dependencies: ToolId[];
}
export interface InstalledPackage {
  package: ToolPackage;
  installedAt: string;
  directory: string;
  versionOutput: string;
}
export interface ToolView {
  id: ToolId;
  preference: ToolPreference;
  diagnostic: ExecutableDiagnostic | null;
  checkedAt: string | null;
  selectedPath: string | null;
  importedPaths: string[];
  versions: ToolPackage[];
  installed: InstalledPackage[];
  inUse: string[];
}
export interface MpvScript {
  name: string;
  enabled: boolean;
}
export type SetupConfiguration = 'keep' | 'new' | 'import';
export interface ToolOperation {
  tool: ToolId | null;
  packageId: string | null;
  phase: string;
  downloaded: number;
  total: number;
  error: string | null;
}
export interface ToolsSnapshot {
  tools: ToolView[];
  operation: ToolOperation;
  catalogError: string | null;
  scripts: MpvScript[];
  ownConfiguration: string | null;
  savedConfiguration: boolean;
  canUndoImport: boolean;
}
export interface ConfigDocument {
  name: string;
  text: string;
  revision: string;
}
export interface MpvOption {
  name: string;
  type: string;
  'default-value'?: unknown;
  min?: number;
  max?: number;
  choices?: string[];
  'expects-file'?: boolean;
}
export interface MpvSchema {
  executable: string;
  version: string;
  options: MpvOption[];
}
export const toolNames: Record<ToolId, string> = {
  mpv: 'MPV',
  ytdlp: 'yt-dlp',
  streamlink: 'Streamlink',
  ffmpeg: 'FFmpeg + FFprobe',
  deno: 'Deno',
  uosc: 'uosc',
  thumbfast: 'thumbfast',
  'sub-select': 'sub-select',
};
export const isPlugin = (id: ToolId) =>
  ['uosc', 'thumbfast', 'sub-select'].includes(id);
export const toolsApi = {
  get: () => call<ToolsSnapshot>('tools_get'),
  check: (tool: ToolId) => call<void>('tools_check', { tool }),
  preference: (tool: ToolId, preference: ToolPreference) =>
    call<void>('tools_set_preference', { tool, preference }),
  install: (tool: ToolId) => call<void>('tools_install', { tool }),
  activate: (tool: ToolId, packageId: string) =>
    call<void>('tools_activate', { tool, packageId }),
  rollback: (tool: ToolId) => call<void>('tools_rollback', { tool }),
  repair: (packageId: string) => call<void>('tools_repair', { packageId }),
  setup: (configuration: SetupConfiguration, directory?: string) =>
    call<void>('mpv_setup', { configuration, directory }),
  files: () => call<string[]>('mpv_config_files'),
  read: (name: string) => call<ConfigDocument>('mpv_config_read', { name }),
  save: (name: string, text: string, revision: string) =>
    call<ConfigDocument>('mpv_config_save', { name, text, revision }),
  importConfig: (directory: string) =>
    call<void>('mpv_config_import', { directory }),
  undoImport: () => call<void>('mpv_config_undo_import'),
  addScript: (path: string) => call<void>('mpv_script_add', { path }),
  enableScript: (name: string, enabled: boolean) =>
    call<void>('mpv_script_enable', { name, enabled }),
  deleteScript: (name: string) => call<void>('mpv_script_delete', { name }),
  deletePluginCopy: (tool: ToolId) =>
    call<void>('mpv_plugin_copy_delete', { tool }),
  openDirectory: (scripts: boolean) =>
    call<void>('mpv_open_configuration_directory', { scripts }),
  schema: () => call<MpvSchema>('mpv_options'),
};
