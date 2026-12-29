<script lang="ts">
  import { open } from '@tauri-apps/plugin-dialog';
  import { normalizeError } from '../providers/api';
  import ConfirmDialog from '../providers/components/ui/ConfirmDialog.svelte';
  import {
    isPlugin,
    toolNames,
    toolsApi,
    type ToolId,
    type ToolsSnapshot,
    type ToolView,
  } from '../providers/tools-api';
  import {
    activeToolPackage,
    availableToolUpdate,
    packageVersion,
    toolOperationActive,
  } from '../providers/tools-presentation';
  import { toolsState } from '../providers/tools-state';
  import Button from '../ui/Button.svelte';
  import SettingRow from '../ui/SettingRow.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import Switch from '../ui/Switch.svelte';
  import { groupHeadingClass } from '../ui/styles';
  import RowMenu, { type RowAction } from './RowMenu.svelte';
  import ToolProgress from './ToolProgress.svelte';

  let {
    snapshot,
    edit,
  }: { snapshot: ToolsSnapshot; edit: (file: string) => void } = $props();

  const about: Partial<Record<ToolId, { does: string; file: string }>> = {
    uosc: { does: 'On-screen controls', file: 'uosc.conf' },
    thumbfast: { does: 'Thumbnails on the timeline', file: 'thumbfast.conf' },
    'sub-select': {
      does: 'Picks subtitles by language',
      file: 'sub-select.json',
    },
  };
  const plugins = $derived(snapshot.tools.filter((tool) => isPlugin(tool.id)));
  let error = $state('');
  let scriptErrors = $state<Record<string, string>>({});
  let toggling = $state<Record<string, boolean>>({});
  let deletion = $state<{ name: string; run: () => Promise<void> } | null>(
    null,
  );
  let deletionError = $state('');
  let deleting = $state(false);
  // Named while it closes, too.
  let deletedName = $state('');

  const installLabel = 'Installing…';
  const enabled = (tool: ToolView) =>
    $toolsState.pending[tool.id] === installLabel ||
    (tool.preference.enabled &&
      (tool.preference.source === 'managed'
        ? Boolean(activeToolPackage(tool))
        : tool.importedPaths.length > 0));

  function detail(tool: ToolView) {
    const { does } = about[tool.id]!;
    if (!enabled(tool)) return does;
    if (tool.preference.source !== 'managed') return `${does} · your copy`;
    const active = activeToolPackage(tool);
    const update = availableToolUpdate(tool);
    return [
      does,
      active && packageVersion(active.package),
      update && `${packageVersion(update)} is available`,
    ]
      .filter(Boolean)
      .join(' · ');
  }

  function official(tool: ToolView) {
    if (activeToolPackage(tool))
      void toolsState.preference(tool.id, { source: 'managed', enabled: true });
    else
      void toolsState.run(
        tool.id,
        () => toolsApi.install(tool.id),
        installLabel,
      );
  }

  function toggle(tool: ToolView, on: boolean) {
    const copy = tool.importedPaths.length > 0;
    if (!on) void toolsState.preference(tool.id, { enabled: false });
    else if (
      copy &&
      (tool.preference.source !== 'managed' || !tool.installed.length)
    )
      void toolsState.preference(tool.id, { source: 'custom', enabled: true });
    else official(tool);
  }

  function pluginActions(tool: ToolView): RowAction[] {
    const copy = tool.importedPaths.length > 0;
    const { file } = about[tool.id]!;
    const mine = tool.preference.source !== 'managed';
    const update = availableToolUpdate(tool);
    const on = enabled(tool);
    return [
      ...(on && update
        ? [
            {
              label: `Update to ${packageVersion(update)}`,
              select: () =>
                void toolsState.run(
                  tool.id,
                  () => toolsApi.install(tool.id),
                  installLabel,
                ),
            },
          ]
        : []),
      ...(on && copy
        ? [
            mine
              ? {
                  label: 'Use the official version',
                  select: () => official(tool),
                }
              : {
                  label: 'Use my copy',
                  select: () =>
                    void toolsState.preference(tool.id, {
                      source: 'custom',
                      enabled: true,
                    }),
                },
          ]
        : []),
      ...(on
        ? [
            {
              label: `Edit ${file}`,
              select: () => edit(`script-opts/${file}`),
            },
          ]
        : []),
      ...(copy
        ? [
            {
              label: 'Delete my copy…',
              danger: true,
              select: () =>
                confirmDeletion(`your copy of ${tool.id}`, () =>
                  toolsApi.deletePluginCopy(tool.id),
                ),
            },
          ]
        : []),
    ];
  }

  function confirmDeletion(name: string, run: () => Promise<void>) {
    deletionError = '';
    deletedName = name;
    deletion = { name, run };
  }

  async function confirmed() {
    if (!deletion) return;
    deleting = true;
    try {
      await deletion.run();
      await toolsState.refresh().catch(() => {});
      deletion = null;
    } catch (caught) {
      deletionError = normalizeError(caught).message;
    } finally {
      deleting = false;
    }
  }

  async function attempt(action: () => Promise<unknown>) {
    error = '';
    try {
      await action();
    } catch (caught) {
      error = normalizeError(caught).message;
    }
  }

  async function toggleScript(name: string, on: boolean) {
    toggling[name] = on;
    delete scriptErrors[name];
    try {
      await toolsApi.enableScript(name, on);
      await toolsState.refresh().catch(() => {});
    } catch (caught) {
      scriptErrors[name] = normalizeError(caught).message;
    }
    delete toggling[name];
  }

  const addScript = () =>
    attempt(async () => {
      const path = await open({
        multiple: false,
        title: 'Add a script',
        filters: [{ name: 'MPV script', extensions: ['lua', 'js'] }],
      });
      if (typeof path !== 'string') return;
      await toolsApi.addScript(path);
      await toolsState.refresh().catch(() => {});
    });
</script>

{#snippet problem(message: string)}
  <p class="mt-0.75 mb-0 text-xs leading-relaxed text-danger" role="alert">
    {message}
  </p>
{/snippet}

<SettingsCard title="Plugins">
  {#snippet actions()}
    <Button
      variant="ghost"
      size="sm"
      onclick={() => void attempt(() => toolsApi.openDirectory(true))}
      >Open folder</Button
    >
    <Button variant="secondary" size="sm" onclick={() => void addScript()}
      >Add a script…</Button
    >
  {/snippet}
  {#if error}<div class="px-5.5 py-3 compact:px-4">
      {@render problem(error)}
    </div>{/if}
  {#each plugins as tool (tool.id)}
    <SettingRow
      label={toolNames[tool.id]}
      class="min-h-16 compact:grid-cols-[minmax(0,1fr)_auto]"
    >
      {#snippet description()}
        {#if $toolsState.errors[tool.id]}{@render problem(
            $toolsState.errors[tool.id]!,
          )}
        {:else}<p class="mt-0.75 mb-0 text-xs leading-relaxed text-muted">
            {detail(tool)}
          </p>{/if}
      {/snippet}
      {#snippet children({ labelId })}
        {#if toolOperationActive(snapshot.operation) && snapshot.operation.tool === tool.id}
          <div class="flex w-48 max-w-full">
            <ToolProgress operation={snapshot.operation} />
          </div>
        {:else}<RowMenu
            name={toolNames[tool.id]}
            actions={pluginActions(tool)}
          />{/if}
        <Switch
          labelledby={labelId}
          checked={enabled(tool)}
          disabled={$toolsState.pending[tool.id] === installLabel}
          onCheckedChange={(on) => toggle(tool, on)}
        />
      {/snippet}
    </SettingRow>
  {/each}
  {#if snapshot.scripts.length}
    <div>
      <h3 class={groupHeadingClass}>Your scripts</h3>
      <div class="divide-y divide-line">
        {#each snapshot.scripts as script (script.name)}
          <SettingRow
            label={script.name}
            class="font-mono compact:grid-cols-[minmax(0,1fr)_auto]"
          >
            {#snippet description()}
              {#if scriptErrors[script.name]}{@render problem(
                  scriptErrors[script.name],
                )}{/if}
            {/snippet}
            {#snippet children({ labelId })}
              <RowMenu
                name={script.name}
                actions={[
                  {
                    label: 'Delete…',
                    danger: true,
                    select: () =>
                      confirmDeletion(script.name, () =>
                        toolsApi.deleteScript(script.name),
                      ),
                  },
                ]}
              />
              <Switch
                labelledby={labelId}
                checked={toggling[script.name] ?? script.enabled}
                onCheckedChange={(on) => void toggleScript(script.name, on)}
              />
            {/snippet}
          </SettingRow>
        {/each}
      </div>
    </div>
  {/if}
</SettingsCard>

<ConfirmDialog
  open={deletion !== null}
  eyebrow="MPV"
  title={`Delete ${deletedName}?`}
  message="The file is removed from the MPV configuration in Thelxinoe."
  confirmLabel="Delete"
  danger
  busy={deleting}
  error={deletionError}
  onConfirm={() => void confirmed()}
  onCancel={() => (deletion = null)}
/>
