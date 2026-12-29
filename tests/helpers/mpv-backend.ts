import type { Page } from '@playwright/test';
import { installUiFixture } from './ui-fixture';

export interface MpvBackendState {
  detected: boolean;
  installed: boolean;
  config: string;
  ownConfiguration: string | null;
}

/** The desktop shell with an MPV, plugins and configuration kept in the page. */
export async function installMpvBackend(
  page: Page,
  initial: Partial<MpvBackendState> = {},
) {
  const fixture = await installUiFixture(page, { signedIn: true });
  const state: MpvBackendState = {
    detected: true,
    installed: false,
    config: '',
    ownConfiguration: '/home/viewer/.config/mpv',
    ...initial,
  };
  await page.addInitScript((initial: MpvBackendState) => {
    type Json = Record<string, unknown>;
    const bridge = window as unknown as Json & {
      mpvCalls: { command: string; args: Json }[];
      mpvFiles: Record<string, string>;
      mpvPicked: string | null;
      finishInstall: () => void;
      emitDesktopEvent: (name: string, payload: unknown) => void;
    };
    bridge.isTauri = true;
    bridge.mpvCalls = [];
    bridge.mpvPicked = null;
    bridge.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
    let callback = 0;
    const callbacks = new Map<number, (event: unknown) => void>();
    const listeners = new Map<string, number>();
    bridge.emitDesktopEvent = (event, payload) =>
      callbacks.get(listeners.get(event) ?? -1)?.({ event, id: 1, payload });

    const version = (tool: string, version: string, publishedAt: string) => ({
      id: `${tool}-${version}`,
      tool,
      version,
      channel: 'recommended',
      recommended: true,
      publishedAt,
    });
    const versions: Record<string, Json[]> = {
      mpv: [version('mpv', '0.42.0', '2026-12-22T00:00:00Z')],
      uosc: [version('uosc', '5.13.0', '2026-08-03T00:00:00Z')],
      thumbfast: [version('thumbfast', '330d25ff55c7', '2026-12-13T00:00:00Z')],
      'sub-select': [
        version('sub-select', '26d24a0fd1d6', '2025-04-04T00:00:00Z'),
      ],
    };
    const preferences: Record<string, Json> = {};
    const tools = Object.keys(versions).map((id) => {
      preferences[id] = {
        source: 'system',
        customPath: null,
        active: null,
        previous: null,
        updatePolicy: 'automatic',
        channel: 'recommended',
        enabled: false,
        heldVersions: [],
      };
      return { id, installed: [] as Json[], importedPaths: [] as string[] };
    });
    const tool = (id: string) => tools.find((item) => item.id === id)!;
    const installPackage = (id: string, item = versions[id][0]) => {
      if (!tool(id).installed.some((entry) => entry.package === item))
        tool(id).installed.push({ package: item });
      Object.assign(preferences[id], {
        source: 'managed',
        active: item.id,
        enabled: true,
      });
    };
    let scripts: { name: string; enabled: boolean }[] = [];
    let saved = false;
    let undo: (() => void) | null = null;
    const files: Record<string, string> = (bridge.mpvFiles = {});
    const useConfiguration = (own: boolean) => {
      saved = true;
      Object.keys(files).forEach((name) => delete files[name]);
      Object.assign(
        files,
        own
          ? {
              'mpv.conf': initial.config,
              'input.conf': 'SPACE cycle pause\n',
              'script-opts/uosc.conf': 'timeline_style=line\n',
            }
          : { 'mpv.conf': '', 'input.conf': '' },
      );
      scripts = own
        ? [
            { name: 'kwin-ontop.lua', enabled: true },
            { name: 'mpvSockets.lua', enabled: true },
          ]
        : [];
      tool('thumbfast').importedPaths = own ? ['scripts/thumbfast.lua'] : [];
      Object.assign(preferences.thumbfast, { source: 'custom', enabled: own });
    };
    if (initial.installed) {
      installPackage('mpv');
      useConfiguration(true);
      installPackage('uosc');
    }
    const operation = (phase: string, downloaded = 0) => ({
      tool: 'mpv',
      packageId: 'mpv-0.42.0',
      phase,
      downloaded,
      total: 62_000_000,
      error: null,
    });
    const revision = (name: string) => `revision of ${files[name] ?? ''}`;
    const document = (name: string) => ({
      name,
      text: files[name] ?? '',
      revision: revision(name),
    });
    const commands: Record<string, (args: Json) => unknown> = {
      server_url: () => location.origin,
      async backend_request(args) {
        const response = await fetch(`/api/v1${args.path}`, {
          method: String(args.method),
          headers: { 'Content-Type': 'application/json' },
          ...(args.body ? { body: JSON.stringify(args.body) } : {}),
        });
        return { status: response.status, body: await response.json() };
      },
      mpv_sessions: () => [],
      'plugin:app|version': () => '0.0.0',
      desktop_update_status: () => null,
      'plugin:event|listen'(args) {
        listeners.set(String(args.event), Number(args.handler));
        return ++callback;
      },
      'plugin:dialog|open': () => bridge.mpvPicked,
      tools_get: () =>
        structuredClone({
          tools: tools.map((item) => ({
            ...item,
            preference: preferences[item.id],
            diagnostic:
              item.id !== 'mpv'
                ? null
                : {
                    kind: 'mpv',
                    detected:
                      initial.detected || preferences.mpv.source !== 'system',
                    path: initial.detected ? '/usr/bin/mpv' : null,
                    version: initial.detected
                      ? 'mpv v0.41.0 Copyright © 2000-2025 mpv/MPlayer'
                      : null,
                  },
            checkedAt: null,
            selectedPath: null,
            versions: versions[item.id],
            inUse: [],
          })),
          operation: operation(''),
          catalogError: null,
          scripts,
          ownConfiguration: initial.ownConfiguration,
          savedConfiguration: saved,
          canUndoImport: undo !== null,
        }),
      tools_set_preference: ({ tool, preference }) =>
        Object.assign(preferences[String(tool)], preference),
      tools_install: ({ tool }) => installPackage(String(tool)),
      async mpv_setup({ configuration }) {
        bridge.emitDesktopEvent(
          'tools-progress',
          operation('downloading', 31_000_000),
        );
        await new Promise<void>((resolve) => (bridge.finishInstall = resolve));
        if (configuration !== 'keep')
          useConfiguration(configuration === 'import');
        installPackage('mpv');
        if (configuration === 'new') {
          installPackage('uosc');
          installPackage('thumbfast');
        }
        bridge.emitDesktopEvent('tools-progress', operation('complete'));
      },
      mpv_config_files: () => Object.keys(files),
      mpv_config_read: ({ name }) => document(String(name)),
      mpv_config_save({ name, text, revision: expected }) {
        const file = String(name);
        if (revision(file) !== expected)
          throw { category: 'validation', message: 'This file changed.' };
        const refused = String(text)
          .split('\n')
          .findIndex((line) => line.startsWith('typo='));
        if (refused >= 0)
          throw {
            category: 'validation',
            message: `Line ${refused + 1}: typo (option not found)`,
          };
        files[file] = String(text);
        undo = null;
        return document(file);
      },
      mpv_config_import() {
        const previous = { ...files };
        const previousScripts = scripts;
        useConfiguration(true);
        undo = () => {
          Object.keys(files).forEach((name) => delete files[name]);
          Object.assign(files, previous);
          scripts = previousScripts;
        };
      },
      mpv_config_undo_import() {
        undo?.();
        undo = null;
      },
      mpv_script_add: ({ path }) => {
        scripts = [
          ...scripts,
          { name: String(path).split('/').at(-1)!, enabled: true },
        ];
      },
      mpv_script_enable({ name, enabled }) {
        scripts = scripts.map((script) =>
          script.name === name
            ? { ...script, enabled: Boolean(enabled) }
            : script,
        );
      },
      mpv_script_delete({ name }) {
        scripts = scripts.filter((script) => script.name !== name);
      },
      mpv_plugin_copy_delete({ tool: id }) {
        tool(String(id)).importedPaths = [];
        preferences[String(id)].enabled = false;
      },
      mpv_options: () => ({
        executable: '/usr/bin/mpv',
        version: 'mpv',
        options: [
          { name: 'sub-color', type: 'Color', 'default-value': '#FFFFFFFF' },
          { name: 'sub-shadow-color', type: 'Color' },
          { name: 'border', type: 'Flag', 'default-value': true },
          { name: 'gpu-api', type: 'String', 'default-value': 'auto' },
          {
            name: 'tone-mapping',
            type: 'Choice',
            choices: ['auto', 'clip', 'spline'],
            'default-value': 'auto',
          },
        ],
      }),
    };
    bridge.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: 'main' },
        currentWebview: { label: 'main' },
      },
      transformCallback: (handler: (event: unknown) => void) => {
        callbacks.set(++callback, handler);
        return callback;
      },
      unregisterCallback() {},
      async invoke(command: string, args: Json = {}) {
        if (/^(tools|mpv)_/.test(command))
          bridge.mpvCalls.push({ command, args });
        return commands[command]?.(args) ?? null;
      },
    };
    localStorage.setItem(
      `thelxinoe:${location.origin}:layout-fixture:navigation`,
      JSON.stringify({ section: 'Settings', settingsSection: 'mpv' }),
    );
  }, state);
  return fixture;
}
